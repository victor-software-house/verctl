use std::collections::BTreeMap;
use std::env;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table};
use verctl_core::config::{self, Attest};
use verctl_github as github;

use super::{Artifact, Context, Declared, KEY, Request, utf8};

/// The OIDC issuer of GitHub Actions, which a keyless bundle's certificate
/// names.
pub(super) const ISSUER: &str = "https://token.actions.githubusercontent.com";

/// The variable that contains the URL a GitHub Actions job requests its OIDC
/// token from. The job needs `id-token: write` for the runner to set it.
pub(super) const OIDC_URL: &str = "ACTIONS_ID_TOKEN_REQUEST_URL";

/// The variable that contains the bearer token for [`OIDC_URL`].
pub(super) const OIDC_TOKEN: &str = "ACTIONS_ID_TOKEN_REQUEST_TOKEN";

/// The audience of the OIDC token, which Sigstore's Fulcio accepts.
pub(super) const OIDC_AUDIENCE: &str = "sigstore";

/// How long the OIDC token request may take.
pub(super) const OIDC_TIMEOUT: Duration = Duration::from_secs(30);

/// The packslip executable `release packslip` runs from `PATH`.
pub(super) const PROGRAM: &str = "packslip";

/// How long `packslip create` may run. It hashes every tarball and reads the
/// executables inside each one; recent releases sign in seconds.
pub(super) const TIMEOUT: Duration = Duration::from_mins(10);

/// The URL and bearer token of the job's OIDC token request.
pub(super) struct OidcRequest {
    /// The value of [`OIDC_URL`].
    pub(super) url: String,
    /// The value of [`OIDC_TOKEN`].
    pub(super) token: String,
}

impl OidcRequest {
    /// The request the runner describes in [`OIDC_URL`] and [`OIDC_TOKEN`].
    ///
    /// # Errors
    ///
    /// Returns an error naming both variables when either is unset or empty.
    pub(super) fn from_env() -> Result<Self> {
        let read = |name| env::var(name).ok().filter(|value| !value.is_empty());
        match (read(OIDC_URL), read(OIDC_TOKEN)) {
            (Some(url), Some(token)) => Ok(Self { url, token }),
            _ => Err(anyhow!(
                "keyless signing needs the job's OIDC token, and {OIDC_URL} or {OIDC_TOKEN} is unset: run on GitHub Actions with `id-token: write`, or sign with {KEY}"
            )),
        }
    }
}

/// The `packslip verify` argv for `bundle`, which prints the verified report
/// as JSON.
///
/// A key-signed bundle must match the public key and has no log entry. A
/// keyless one must come from GitHub Actions' issuer and the certificate
/// identity of `identity`, the workflow that signed.
///
/// The statement names `github.com/<owner>/<repo>`. Under that project,
/// packslip requires the certificate's source repository to be that
/// repository. `--source-repository` cannot do this beside `--identity`.
pub(super) fn verify_argv(
    context: &Context,
    bundle: &Path,
    identity: Option<&str>,
) -> Result<Vec<String>> {
    let mut argv = vec![
        utf8(&context.packslip)?.to_owned(),
        "verify".to_owned(),
        "--json".to_owned(),
    ];
    if let Some(pubkey) = &context.pubkey {
        argv.extend([
            "--pubkey".to_owned(),
            pubkey.clone(),
            "--allow-unlogged".to_owned(),
        ]);
    } else {
        let identity = identity.context("a keyless bundle needs the signing identity")?;
        argv.extend([
            "--issuer".to_owned(),
            ISSUER.to_owned(),
            "--identity".to_owned(),
            identity.to_owned(),
        ]);
    }
    argv.push(utf8(bundle)?.to_owned());
    Ok(argv)
}

/// The certificate identity of the job that signs: `server` and the
/// `job_workflow_ref` claim of the OIDC token the job requests for
/// [`OIDC_AUDIENCE`], as Fulcio records it.
///
/// The claim names the reusable workflow when one runs the step, and the
/// caller's workflow otherwise. Since the runner issued the token, the claim
/// is read without checking the signature. No error or log shows the token.
pub(super) fn signer_identity(oidc: &OidcRequest, server: &str) -> Result<String> {
    let workflow_ref = workflow_ref(oidc)?;
    Ok(format!("{server}/{workflow_ref}"))
}

/// The `job_workflow_ref` claim of the token `oidc` issues.
fn workflow_ref(oidc: &OidcRequest) -> Result<String> {
    #[derive(Deserialize)]
    struct Claims {
        job_workflow_ref: String,
    }
    let token = github::fetch_oidc_token(
        &oidc.url,
        &oidc.token,
        OIDC_AUDIENCE,
        OIDC_URL,
        OIDC_TIMEOUT,
    )?;
    let payload = token
        .split('.')
        .nth(1)
        .ok_or_else(|| anyhow!("the OIDC token of {OIDC_URL} is not a JWT"))?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload)
        .ok()
        .with_context(|| format!("the OIDC token of {OIDC_URL} is not base64url"))?;
    let claims: Claims = serde_json::from_slice(&payload)
        .ok()
        .with_context(|| format!("the OIDC token of {OIDC_URL} has no job_workflow_ref claim"))?;
    ensure!(
        !claims.job_workflow_ref.is_empty(),
        "the OIDC token of {OIDC_URL} has an empty job_workflow_ref claim"
    );
    Ok(claims.job_workflow_ref)
}

/// The part of the `packslip verify --json` report that the check reads.
#[derive(Debug, Deserialize)]
struct Report {
    /// The artifacts the verified statement lists.
    artifacts: Vec<Listed>,
}

/// One artifact of the verified statement.
#[derive(Debug, Deserialize)]
struct Listed {
    /// The file name.
    name: String,
    /// What the statement records the artifact requires of the host, by key.
    #[serde(default)]
    requires: BTreeMap<String, serde_json::Value>,
}

/// Fails when the signed statement records no value for a key that a target's
/// `packslip.requires` sets. packslip drops a key it does not know, so a
/// misspelled one would otherwise ship unrecorded.
pub(super) fn ensure_recorded(tarballs: &[Declared], report: &str) -> Result<()> {
    let report: Report = serde_json::from_str(report).context("the packslip verify report")?;
    for declared in tarballs {
        let Some(wanted) = declared.table.get("requires").and_then(Item::as_table_like) else {
            continue;
        };
        let listed = report
            .artifacts
            .iter()
            .find(|listed| listed.name == declared.name)
            .with_context(|| {
                format!(
                    "the signed statement lists no {}, of target {}",
                    declared.name, declared.id
                )
            })?;
        for (key, _) in wanted.iter() {
            ensure!(
                listed.requires.contains_key(key),
                "target {}: the signed statement records no requires.{key} for {}, so packslip dropped the key it sets in assets.{}.packslip: check its spelling",
                declared.id,
                declared.name,
                declared.id
            );
        }
    }
    Ok(())
}

/// The release.toml `packslip create` reads: the repository's manifest, or
/// `bin` alone when it names none, then an `[[artifact]]` entry for each
/// tarball with its path and its target's table.
pub(super) fn release_toml_text(request: &Request<'_>, artifacts: &[Artifact]) -> Result<String> {
    let mut document = if let Some(path) = request.manifest {
        config::read_packslip_manifest(path, path)?
    } else {
        let mut document = DocumentMut::new();
        document.insert("bin", toml_edit::value(Array::from_iter([request.bin])));
        document
    };
    let mut entries = ArrayOfTables::new();
    for artifact in artifacts {
        let mut entry = Table::new();
        entry.insert("path", toml_edit::value(utf8(&artifact.path)?));
        for (key, item) in artifact.table.entries() {
            entry.insert(key, item.clone());
        }
        entries.push(entry);
    }
    document.insert("artifact", Item::ArrayOfTables(entries));
    Ok(document.to_string())
}

/// The `packslip create` argv: the release.toml, how it signs, the release's
/// identity and URLs, the output directory, then one `--provenance` per
/// tarball unless the mode is `false`.
///
/// A key signs with `--key` and `--no-log`. Without one, `--sign oidc` signs
/// keyless with the job's identity. The tarballs come from the release.toml.
pub(super) fn create_argv(
    request: &Request<'_>,
    context: &Context,
    key: Option<&Path>,
    release_toml: &Path,
    artifacts: &[Artifact],
) -> Result<Vec<String>> {
    let repo = format!("{}/{}", context.repo.owner, context.repo.name);
    let server = &context.server;
    let tag = request.tag;
    let mut argv = vec![
        utf8(&context.packslip)?.to_owned(),
        "create".to_owned(),
        "--manifest".to_owned(),
        utf8(release_toml)?.to_owned(),
    ];
    if let Some(key) = key {
        argv.push("--key".to_owned());
        argv.push(utf8(key)?.to_owned());
        argv.push("--no-log".to_owned());
    } else {
        argv.push("--sign".to_owned());
        argv.push("oidc".to_owned());
    }
    argv.extend([
        "--project".to_owned(),
        format!("github.com/{repo}"),
        "--version".to_owned(),
        request.version.to_owned(),
        "--tag".to_owned(),
        tag.to_owned(),
        "--commit".to_owned(),
        request.commit.to_owned(),
        "--source-repo".to_owned(),
        format!("{server}/{repo}"),
        "--url-base".to_owned(),
        format!("{server}/{repo}/releases/download/{tag}"),
        "--notes-url".to_owned(),
        format!("{server}/{repo}/releases/tag/{tag}"),
        "--out".to_owned(),
        utf8(request.assets_dir)?.to_owned(),
    ]);
    if request.attest != Attest::False {
        for artifact in artifacts {
            argv.push("--provenance".to_owned());
            argv.push(format!(
                "{name}={api}/repos/{repo}/attestations/sha256:{sha256}",
                name = artifact.name,
                api = context.api,
                sha256 = artifact.sha256
            ));
        }
    }
    Ok(argv)
}
