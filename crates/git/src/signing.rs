//! Caller-key SSH and `OpenPGP` commit signing honoring resolved git config
//! (`commit.gpgsign`, `gpg.format`, `user.signingkey`, `gpg.ssh.program`, and
//! `gpg.program`).

#[cfg(unix)]
use std::fs::Permissions;
use std::path::PathBuf;
use std::time::Duration;
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};
use gix::bstr::ByteSlice;
use gix::objs::{Commit, WriteTo as _};
use tempfile::NamedTempFile;
use verctl_core::process;

/// Maximum time allowed for an external SSH or GPG signing program.
const SIGN_TIMEOUT: Duration = Duration::from_mins(1);

/// Signs `commit` when the repository's resolved git config sets
/// `commit.gpgsign = true`, returning the armored signature to embed under the
/// `gpgsig` commit header, or `None` when signing is disabled.
///
/// # Errors
///
/// Returns an error when signing is enabled but `user.signingkey` is missing,
/// `gpg.format` is unsupported, or the signing program fails.
pub(crate) fn sign_commit_if_configured(
    repo: &gix::Repository,
    commit: &Commit,
) -> Result<Option<String>> {
    let config = repo.config_snapshot();
    let enabled = config.boolean("commit.gpgsign").unwrap_or(false);
    if !enabled {
        return Ok(None);
    }

    let format = config.string("gpg.format").map_or_else(
        || "openpgp".to_owned(),
        |val| val.to_str_lossy().into_owned(),
    );
    let signing_key = config
        .string("user.signingkey")
        .map(|val| val.to_str_lossy().trim().to_owned())
        .filter(|val| !val.is_empty())
        .context("commit.gpgsign is true, but user.signingkey is unset")?;

    let mut payload_bytes = Vec::new();
    commit
        .write_to(&mut payload_bytes)
        .context("serialize commit payload for signing")?;
    let payload = String::from_utf8(payload_bytes)
        .context("commit payload for signing must be valid UTF-8")?;

    let signature = match format.as_str() {
        "ssh" => {
            let program = config.string("gpg.ssh.program").map_or_else(
                || "ssh-keygen".to_owned(),
                |val| val.to_str_lossy().into_owned(),
            );
            sign_ssh(&program, &signing_key, &payload)?
        }
        "openpgp" => {
            let program = config
                .string("gpg.program")
                .map_or_else(|| "gpg".to_owned(), |val| val.to_str_lossy().into_owned());
            sign_openpgp(&program, &signing_key, &payload)?
        }
        other => bail!(r#"unsupported gpg.format {other:?}: expected "ssh" or "openpgp""#),
    };
    Ok(Some(signature))
}

fn sign_ssh(program: &str, signing_key: &str, payload: &str) -> Result<String> {
    let (_temp_key_file, key_path) = resolve_ssh_key_path(signing_key)?;
    let key_arg = key_path
        .to_str()
        .with_context(|| format!("SSH signing key path is not UTF-8: {}", key_path.display()))?;
    let argv = process::argv(&[program, "-Y", "sign", "-n", "git", "-f", key_arg]);
    let output = process::filter_limited(&argv, payload, &[], SIGN_TIMEOUT, 64 * 1024)
        .with_context(|| format!("sign commit via {program}"))?;
    let trimmed = output.trim_end_matches(['\r', '\n']);
    ensure!(
        trimmed.starts_with("-----BEGIN SSH SIGNATURE-----")
            && trimmed.ends_with("-----END SSH SIGNATURE-----"),
        "{program} did not emit an armored SSH signature"
    );
    Ok(format!("{trimmed}\n"))
}

fn sign_openpgp(program: &str, signing_key: &str, payload: &str) -> Result<String> {
    let argv = process::argv(&[program, "--status-fd=2", "-bsau", signing_key]);
    let output = process::filter_limited(&argv, payload, &[], SIGN_TIMEOUT, 64 * 1024)
        .with_context(|| format!("sign commit via {program}"))?;
    let trimmed = output.trim_end_matches(['\r', '\n']);
    ensure!(
        trimmed.starts_with("-----BEGIN PGP SIGNATURE-----")
            && trimmed.ends_with("-----END PGP SIGNATURE-----"),
        "{program} did not emit an armored PGP signature"
    );
    Ok(format!("{trimmed}\n"))
}

/// Resolves `user.signingkey` for `ssh-keygen -Y sign -f <path>`:
///
/// - `key::<public-key-line>` writes a `0600` temporary key file kept alive
///   until signing completes (matching Git's SSH agent / `signd` convention).
/// - Leading `~/` expands against `HOME`.
fn resolve_ssh_key_path(signing_key: &str) -> Result<(Option<NamedTempFile>, PathBuf)> {
    if let Some(literal) = signing_key.strip_prefix("key::") {
        let trimmed = literal.trim();
        ensure!(
            !trimmed.is_empty(),
            "user.signingkey `key::` literal is empty"
        );
        let temp = NamedTempFile::new().context("create temporary SSH public key file")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(temp.path(), Permissions::from_mode(0o600))
                .context("chmod temporary SSH public key file")?;
        }
        fs::write(temp.path(), format!("{trimmed}\n"))
            .context("write temporary SSH public key file")?;
        let path = temp.path().to_path_buf();
        return Ok((Some(temp), path));
    }
    if let Some(rest) = signing_key.strip_prefix("~/") {
        let home = env::var_os("HOME").context("HOME is unset while expanding user.signingkey")?;
        return Ok((None, PathBuf::from(home).join(rest)));
    }
    Ok((None, PathBuf::from(signing_key)))
}
