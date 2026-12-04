//! macOS Developer ID signing, notarization, and post-build verification for
//! release assets.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};
use ctl_core::formatdoc;
use serde::Deserialize;
use tempfile::TempDir;
use verctl_core::process;

use super::expand;

/// Environment variable naming the `.p8` App Store Connect API key file.
pub(super) const NOTARY_KEY_PATH: &str = "NOTARY_KEY_PATH";
/// Environment variable naming the App Store Connect API key ID.
pub(super) const NOTARY_KEY_ID: &str = "NOTARY_KEY_ID";
/// Environment variable naming the App Store Connect API issuer UUID.
pub(super) const NOTARY_ISSUER_ID: &str = "NOTARY_ISSUER_ID";
/// Environment variable naming the Developer ID Team ID when exported by
/// `actions/macos-signing`.
pub(super) const MACOS_TEAM_ID: &str = "MACOS_TEAM_ID";

const DEVELOPER_ID_APPLICATION: &str = "Developer ID Application";
const SIGN_TIMEOUT: Duration = Duration::from_mins(2);
const NOTARY_TIMEOUT: Duration = Duration::from_mins(15);

/// Notary API credentials read from the runner environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NotaryCredentials {
    pub(super) key_path: String,
    pub(super) key_id: String,
    pub(super) issuer_id: String,
}

impl NotaryCredentials {
    /// Reads all three notary variables from the process environment, failing
    /// fast with no ad-hoc fallback when any is unset or blank.
    pub(super) fn from_env() -> Result<Self> {
        Self::from_lookup(|name| env::var(name).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let read = |name: &str| -> Result<String> {
            let value = get(name).unwrap_or_default();
            let trimmed = value.trim();
            ensure!(
                !trimmed.is_empty(),
                "{name} is unset or empty: macos_signing requires Developer ID notarization credentials with no ad-hoc fallback"
            );
            Ok(trimmed.to_owned())
        };
        Ok(Self {
            key_path: read(NOTARY_KEY_PATH)?,
            key_id: read(NOTARY_KEY_ID)?,
            issuer_id: read(NOTARY_ISSUER_ID)?,
        })
    }
}

/// Builds a `CARGO_ENCODED_RUSTFLAGS` value that embeds `abs_plist` into the
/// Mach-O `__TEXT,__info_plist` section while preserving any existing flags.
pub(super) fn cargo_rustflags_env(
    existing_encoded: Option<&str>,
    existing_rustflags: Option<&str>,
    abs_plist: &Path,
) -> Result<(&'static str, String)> {
    let plist = path_str(abs_plist, "info_plist")?;
    let mut flags: Vec<String> = match existing_encoded.filter(|value| !value.is_empty()) {
        Some(encoded) => encoded.split('\x1f').map(str::to_owned).collect(),
        None => existing_rustflags
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
    };
    flags.push("-C".to_owned());
    flags.push(format!(
        "link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{plist}"
    ));
    Ok(("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f")))
}

/// Collects regular executable files under `dir` from `entries`, descending
/// into any directory entry so `Pack::Files` archives sign every shipped binary
/// without trying to sign non-executable data files.
pub(super) fn collect_executables(dir: &Path, entries: &[String]) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in entries {
        collect_from_path(&dir.join(entry), &mut found)?;
    }
    Ok(found)
}

fn collect_from_path(path: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        let mut children: Vec<PathBuf> = fs::read_dir(path)
            .with_context(|| format!("read {}", path.display()))?
            .map(|entry| entry.map(|item| item.path()))
            .collect::<std::io::Result<Vec<_>>>()
            .with_context(|| format!("list {}", path.display()))?;
        children.sort();
        for child in children {
            collect_from_path(&child, found)?;
        }
        return Ok(());
    }
    if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
        found.push(path.to_path_buf());
    }
    Ok(())
}

/// Signs, notarizes, and verifies every archive executable before packing.
pub(super) fn sign_and_notarize_archive(
    binaries: &[PathBuf],
    sign_override: Option<&[String]>,
    ctx: &BTreeMap<&str, String>,
) -> Result<()> {
    let creds = NotaryCredentials::from_env()?;
    ensure!(
        !binaries.is_empty(),
        "macos_signing found no executable binaries to sign"
    );
    for binary in binaries {
        let binary_str = path_str(binary, "binary")?;
        if let Some(override_argv) = sign_override {
            let mut sign_ctx = ctx.clone();
            sign_ctx.insert("binary", binary_str.to_owned());
            let argv = expand(override_argv, &sign_ctx);
            process::run_inherit(&argv, SIGN_TIMEOUT).context("assets.<id>.sign")?;
        } else {
            let argv = default_codesign_argv(binary)?;
            process::run_inherit(&argv, SIGN_TIMEOUT).context("codesign")?;
        }
        notarize_binary(binary, &creds)?;
        verify_signed_binary(binary)?;
    }
    Ok(())
}

/// Runs any custom `sign` override for a `format: raw` asset, then verifies
/// its signature and Gatekeeper status by file extension before staging.
pub(super) fn sign_and_verify_raw(
    src: &Path,
    sign_override: Option<&[String]>,
    ctx: &BTreeMap<&str, String>,
) -> Result<()> {
    if let Some(override_argv) = sign_override {
        let file_str = path_str(src, "raw file")?;
        let mut sign_ctx = ctx.clone();
        sign_ctx.insert("file", file_str.to_owned());
        let argv = expand(override_argv, &sign_ctx);
        process::run_inherit(&argv, NOTARY_TIMEOUT).context("assets.<id>.sign")?;
    }
    ensure!(
        src.is_file(),
        "raw asset {} is missing before macOS signing verification",
        src.display()
    );
    let name = src
        .file_name()
        .and_then(|part| part.to_str())
        .with_context(|| format!("raw asset {} has a non-UTF-8 file name", src.display()))?;
    if name.ends_with(".pkg") {
        for argv in pkg_verify_argvs(src)? {
            process::run_inherit(&argv, SIGN_TIMEOUT)
                .with_context(|| format!("verify {}", src.display()))?;
        }
        return Ok(());
    }
    if name.ends_with(".app.zip") {
        return verify_app_zip(src);
    }
    if name.ends_with(".mobileconfig") {
        return verify_mobileconfig(src);
    }
    bail!(
        "{} is unsupported for signed raw verification; expected .pkg, .app.zip, or .mobileconfig",
        src.display()
    )
}

fn notarize_binary(binary: &Path, creds: &NotaryCredentials) -> Result<()> {
    let temp = TempDir::new().context("create notary temporary directory")?;
    let zip = temp.path().join("notarize.zip");
    let ditto = ditto_zip_argv(binary, &zip)?;
    process::run_inherit(&ditto, SIGN_TIMEOUT).context("ditto archive for notarization")?;
    let submit = notary_submit_argv(&zip, creds)?;
    let stdout =
        process::run_limited(&submit, &[], NOTARY_TIMEOUT).context("xcrun notarytool submit")?;
    let result = parse_notary_result(&stdout)?;
    if result.status != "Accepted" {
        let log = result
            .id
            .as_deref()
            .and_then(|id| {
                let argv = notary_log_argv(id, creds);
                process::run_limited(&argv, &[], SIGN_TIMEOUT).ok()
            })
            .unwrap_or_default();
        let trimmed = log.trim();
        if trimmed.is_empty() {
            bail!(
                "notarization failed for {} with status {:?}",
                binary.display(),
                result.status
            );
        }
        bail!(
            "{}",
            formatdoc! {"
                notarization failed for {path} with status {status:?}:
                {trimmed}
            ", path = binary.display(), status = result.status}
            .trim_end()
        );
    }
    Ok(())
}

fn verify_signed_binary(binary: &Path) -> Result<()> {
    let verify = codesign_verify_argv(binary)?;
    process::run_inherit(&verify, SIGN_TIMEOUT)
        .with_context(|| format!("codesign verify {}", binary.display()))?;
    let display = codesign_display_argv(binary)?;
    let output = process::run_captured(&display, &[], SIGN_TIMEOUT)
        .with_context(|| format!("codesign inspect {}", binary.display()))?;
    verify_codesign_streams(&output.stdout, &output.stderr, binary)
}

fn verify_app_zip(src: &Path) -> Result<()> {
    let temp = TempDir::new().context("create app verification directory")?;
    let unzip = ditto_unzip_argv(src, temp.path())?;
    process::run_inherit(&unzip, SIGN_TIMEOUT)
        .with_context(|| format!("unpack {}", src.display()))?;
    let app = find_app_bundle(temp.path())?;
    for argv in app_verify_argvs(&app)? {
        process::run_inherit(&argv, SIGN_TIMEOUT)
            .with_context(|| format!("verify {}", app.display()))?;
    }
    Ok(())
}

fn find_app_bundle(dir: &Path) -> Result<PathBuf> {
    let mut bundles = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry.with_context(|| format!("read entry in {}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() && path.extension().is_some_and(|ext| ext == "app") {
            bundles.push(path);
        }
    }
    ensure!(
        bundles.len() == 1,
        "expected exactly one .app bundle in unpacked archive {}, found {}",
        dir.display(),
        bundles.len()
    );
    bundles
        .into_iter()
        .next()
        .context("missing .app bundle after count check")
}

fn verify_mobileconfig(src: &Path) -> Result<()> {
    let src_str = path_str(src, "mobileconfig")?;
    let decode = process::argv(&["security", "cms", "-D", "-i", src_str]);
    let decoded = process::run_limited(&decode, &[], SIGN_TIMEOUT)
        .with_context(|| format!("decode CMS envelope {}", src.display()))?;
    ensure!(
        !decoded.trim().is_empty(),
        "decoded mobileconfig {} is empty",
        src.display()
    );

    let temp = TempDir::new().context("create mobileconfig verification directory")?;
    let signer = temp.path().join("signer.pem");
    let signer_str = path_str(&signer, "signer certificate")?;
    let cms_verify = process::argv(&[
        "openssl",
        "cms",
        "-verify",
        "-inform",
        "DER",
        "-in",
        src_str,
        "-noverify",
        "-signer",
        signer_str,
        "-out",
        "/dev/null",
    ]);
    process::run_inherit(&cms_verify, SIGN_TIMEOUT)
        .with_context(|| format!("verify CMS signature on {}", src.display()))?;

    let verify_cert = process::argv(&["security", "verify-cert", "-c", signer_str]);
    process::run_inherit(&verify_cert, SIGN_TIMEOUT)
        .with_context(|| format!("verify signer certificate chain for {}", src.display()))?;

    let subject_argv = process::argv(&["openssl", "x509", "-in", signer_str, "-noout", "-subject"]);
    let subject = process::run_limited(&subject_argv, &[], SIGN_TIMEOUT)
        .with_context(|| format!("read signer subject for {}", src.display()))?;
    let signer_team = extract_cert_team_id(&subject).with_context(|| {
        format!(
            "signer certificate for {} lacks an OU Team ID in subject {subject:?}",
            src.display()
        )
    })?;
    let expected_team = resolve_expected_team_id()?;
    ensure!(
        signer_team == expected_team,
        "mobileconfig {} signer Team ID {signer_team:?} does not match expected Developer ID Team ID {expected_team:?}",
        src.display()
    );
    Ok(())
}

fn resolve_expected_team_id() -> Result<String> {
    if let Ok(team) = env::var(MACOS_TEAM_ID) {
        let trimmed = team.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }
    let find_cert = process::argv(&[
        "security",
        "find-certificate",
        "-c",
        DEVELOPER_ID_APPLICATION,
        "-p",
    ]);
    let pem = process::run_limited(&find_cert, &[], SIGN_TIMEOUT)
        .context("read Developer ID Application certificate from keychain")?;
    ensure!(
        !pem.trim().is_empty(),
        "no Developer ID Application certificate found in keychain and {MACOS_TEAM_ID} is unset"
    );
    let subject_argv = process::argv(&["openssl", "x509", "-noout", "-subject"]);
    let subject = process::filter(&subject_argv, &pem, &[])
        .context("parse Developer ID Application certificate subject")?;
    extract_cert_team_id(&subject).with_context(|| {
        format!("Developer ID Application certificate lacks an OU Team ID in subject {subject:?}")
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct NotarySubmission {
    status: String,
    #[serde(default)]
    id: Option<String>,
}

fn parse_notary_result(json: &str) -> Result<NotarySubmission> {
    serde_json::from_str(json).context("parse xcrun notarytool JSON output")
}

fn verify_codesign_streams(stdout: &str, stderr: &str, target: &Path) -> Result<()> {
    let lines = || stdout.lines().chain(stderr.lines());
    ensure!(
        !lines().any(|line| line.contains("Signature=adhoc")),
        "{} carries an ad-hoc signature; Developer ID Application signing is required",
        target.display()
    );
    let has_runtime = lines().any(|line| line.contains("flags=") && line.contains("runtime"));
    ensure!(
        has_runtime,
        "{} is missing hardened runtime flags in codesign inspection output",
        target.display()
    );
    Ok(())
}

fn extract_cert_team_id(subject: &str) -> Option<String> {
    let body = subject
        .trim()
        .strip_prefix("subject=")
        .unwrap_or(subject)
        .trim();
    for segment in body.split([',', '/']) {
        let trimmed = segment.trim();
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() == "OU" {
            let team = value.trim();
            if !team.is_empty() {
                return Some(team.to_owned());
            }
        }
    }
    None
}

fn default_codesign_argv(binary: &Path) -> Result<Vec<String>> {
    let path = path_str(binary, "binary")?;
    Ok(process::argv(&[
        "codesign",
        "--force",
        "--options",
        "runtime",
        "--timestamp",
        "--sign",
        DEVELOPER_ID_APPLICATION,
        path,
    ]))
}

fn ditto_zip_argv(src: &Path, zip_dest: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "ditto",
        "-c",
        "-k",
        "--keepParent",
        path_str(src, "binary")?,
        path_str(zip_dest, "notary zip")?,
    ]))
}

fn ditto_unzip_argv(zip_path: &Path, dest_dir: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "ditto",
        "-x",
        "-k",
        path_str(zip_path, "app zip")?,
        path_str(dest_dir, "unpack directory")?,
    ]))
}

fn notary_submit_argv(zip_path: &Path, creds: &NotaryCredentials) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "xcrun",
        "notarytool",
        "submit",
        path_str(zip_path, "notary zip")?,
        "--key",
        &creds.key_path,
        "--key-id",
        &creds.key_id,
        "--issuer",
        &creds.issuer_id,
        "--wait",
        "--output-format",
        "json",
    ]))
}

fn notary_log_argv(submission_id: &str, creds: &NotaryCredentials) -> Vec<String> {
    process::argv(&[
        "xcrun",
        "notarytool",
        "log",
        submission_id,
        "--key",
        &creds.key_path,
        "--key-id",
        &creds.key_id,
        "--issuer",
        &creds.issuer_id,
    ])
}

fn codesign_verify_argv(binary: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "codesign",
        "--verify",
        "--strict",
        "--verbose=2",
        path_str(binary, "binary")?,
    ]))
}

fn codesign_display_argv(binary: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "codesign",
        "-dv",
        path_str(binary, "binary")?,
    ]))
}

fn pkg_verify_argvs(pkg: &Path) -> Result<[Vec<String>; 3]> {
    let path = path_str(pkg, "pkg")?;
    Ok([
        process::argv(&["pkgutil", "--check-signature", path]),
        process::argv(&["spctl", "--assess", "-vv", "--type", "install", path]),
        process::argv(&["xcrun", "stapler", "validate", path]),
    ])
}

fn app_verify_argvs(app: &Path) -> Result<[Vec<String>; 3]> {
    let path = path_str(app, "app bundle")?;
    Ok([
        process::argv(&[
            "codesign",
            "--verify",
            "--strict",
            "--deep",
            "--verbose=2",
            path,
        ]),
        process::argv(&["spctl", "--assess", "-vv", "--type", "execute", path]),
        process::argv(&["xcrun", "stapler", "validate", path]),
    ])
}

fn path_str<'a>(path: &'a Path, label: &str) -> Result<&'a str> {
    path.to_str()
        .with_context(|| format!("{label} path {} is not valid UTF-8", path.display()))
}

#[cfg(test)]
mod tests;
