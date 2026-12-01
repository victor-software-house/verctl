//! `release packslip`: sign a release's packslip, keyless with the job's
//! identity or with a key and no transparency-log entry.
//!
//! A keyless signature writes the organization, repository, workflow and tag
//! to the public Sigstore log. With [`KEY`] set, [`run`] signs with the secret
//! key that `packslip keygen` wrote instead and passes `--no-log`, so nothing
//! about the release leaves GitHub. Consumers pin the matching public key and
//! accept the missing log entry.
//!
//! The packslip lists every tarball the Release declares. A tarball this run
//! built is in the assets directory, and one an earlier run uploaded is on the
//! draft, so [`run`] downloads each one the directory lacks and checks it
//! against the digest GitHub reports. It then writes a release.toml: the
//! repository's manifest, or `bin` alone when it names none, plus an
//! `[[artifact]]` entry for each tarball that carries its target's
//! `packslip` table. `packslip create` reads that file, so a per-target
//! setting, such as a host minimum, reaches the signed bundle without a file
//! name that changes every version.
//!
//! Once packslip has signed, [`run`] verifies the bundle with
//! `packslip verify`. A keyless bundle must come from the job's issuer and
//! the exact certificate identity of the workflow that signed, which [`run`]
//! reads from the job's OIDC token. The statement names the project
//! `github.com/<owner>/<repo>`, so packslip also requires the certificate's
//! source repository to be this repository. A key-signed bundle must match
//! `packslip.pubkey` from the config, and has no log entry. [`run`] then checks
//! the signed statement for each key a target's `packslip.requires` sets.
//! packslip drops a misspelled key without an error.
//!
//! The key text comes only from [`KEY`], never from argv, and reaches packslip
//! only as a file of mode `0600` in a temporary directory. That directory is
//! removed on every return path. On GitHub Actions it sits under
//! `RUNNER_TEMP`, which the runner empties at the end of the job. A process
//! that aborts therefore leaves no key behind on the runner either.
//!
//! The arguments are the ones the [packslip action] passes for a keyless
//! signature, with [`--sign oidc`][create] for it, or [`--key` and
//! `--no-log`][create] for a key.
//!
//! [packslip action]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/action.yml
//! [create]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/src/main.rs

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fmt};

use anyhow::{Context as _, Result, anyhow, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table};
use verctl_core::config::{self, ArtifactTable, Attest, Config};
use verctl_core::process;
use verctl_github::{self as github, Repo};

use crate::assets::{self, AssetsPlan};
use crate::release;

/// The variable `release packslip` reads the secret key text from: the text
/// of the key file `packslip keygen` writes. No flag takes it, so it never
/// reaches an argv, and no command verctl starts inherits it. Unset or empty,
/// the packslip is signed keyless.
pub const KEY: &str = verctl_core::env::PACKSLIP_KEY;

/// The OIDC issuer of GitHub Actions, which a keyless bundle's certificate
/// names.
const ISSUER: &str = "https://token.actions.githubusercontent.com";

/// The variable that contains the URL a GitHub Actions job requests its OIDC
/// token from. The job needs `id-token: write` for the runner to set it.
const OIDC_URL: &str = "ACTIONS_ID_TOKEN_REQUEST_URL";

/// The variable that contains the bearer token for [`OIDC_URL`].
const OIDC_TOKEN: &str = "ACTIONS_ID_TOKEN_REQUEST_TOKEN";

/// The audience of the OIDC token, which Sigstore's Fulcio accepts.
const OIDC_AUDIENCE: &str = "sigstore";

/// How long the OIDC token request may take.
const OIDC_TIMEOUT: Duration = Duration::from_secs(30);

/// The packslip executable `release packslip` runs from `PATH`.
const PROGRAM: &str = "packslip";

/// How long `packslip create` may run. It hashes every tarball and reads the
/// executables inside each one; recent releases sign in seconds.
const TIMEOUT: Duration = Duration::from_mins(10);

/// The file name of the key inside the temporary directory.
const KEY_FILE: &str = "packslip.key";

/// The start of the name of the folder inside the assets directory that a
/// draft tarball is downloaded into.
const DOWNLOAD_DIR_PREFIX: &str = ".verctl-download-";

/// The file name of the release.toml inside the temporary directory.
const RELEASE_TOML: &str = "release.toml";

/// One tarball the Release declares, and what its target adds to the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    /// The target's id, which names it in an error.
    pub id: String,
    /// The file name, which the Release serves it under.
    pub name: String,
    /// The target's `packslip` table, copied unread into the entry.
    pub table: ArtifactTable,
}

/// The tarballs `plan` declares, in its order, each with the `packslip`
/// table of the target that builds it.
#[must_use]
pub fn declared(config: &Config, plan: &AssetsPlan) -> Vec<Declared> {
    plan.matrix
        .include
        .iter()
        .map(|row| Declared {
            id: row.id.clone(),
            name: row.asset.clone(),
            table: config
                .assets
                .as_ref()
                .and_then(|assets| assets.targets.get(&row.id))
                .map_or_default(|target| target.packslip.clone()),
        })
        .collect()
}

/// What `release packslip` signs: the values the release workflow's plan
/// writes.
#[derive(Debug)]
pub struct Request<'a> {
    /// The repository's packslip manifest, a release.toml, from the directory
    /// verctl runs in. When omitted, the packslip lists `bin` and no resource.
    pub manifest: Option<&'a Path>,
    /// The executable the packslip lists when it has no manifest.
    pub bin: &'a str,
    /// The tarballs the Release declares.
    pub tarballs: &'a [Declared],
    /// The release tag, such as `v1.2.0`.
    pub tag: &'a str,
    /// The version the packslip records, such as `1.2.0`.
    pub version: &'a str,
    /// The commit the release is made at.
    pub commit: &'a str,
    /// Whether each tarball's attestation is linked.
    pub attest: Attest,
    /// The directory containing this run's tarballs, where the downloaded
    /// ones and the bundle are written.
    pub assets_dir: &'a Path,
}

/// What `release packslip` takes from outside the request: the key, the
/// packslip executable, where the temporary directory goes, and the GitHub
/// repository.
pub struct Context {
    /// The secret key text, when the packslip is signed with a key.
    key: Option<String>,
    /// The public key that verifies a key-signed bundle, the config's
    /// `packslip.pubkey`, kept exactly when `key` is set.
    pubkey: Option<String>,
    /// The packslip executable found on `PATH`.
    packslip: PathBuf,
    /// The directory the temporary directory is created in.
    temp: PathBuf,
    /// The repository the release belongs to.
    repo: Repo,
    /// The web root, such as `https://github.com`.
    server: String,
    /// The API root, such as `https://api.github.com`.
    api: String,
    /// The token that reads the draft, needed only when the draft has a
    /// tarball the assets directory lacks.
    token: Option<String>,
    /// Where the job requests the OIDC token that names its signing workflow,
    /// set exactly when the packslip is signed keyless.
    oidc: Option<OidcRequest>,
}

/// The URL and bearer token of the job's OIDC token request.
struct OidcRequest {
    /// The value of [`OIDC_URL`].
    url: String,
    /// The value of [`OIDC_TOKEN`].
    token: String,
}

impl OidcRequest {
    /// The request the runner describes in [`OIDC_URL`] and [`OIDC_TOKEN`].
    ///
    /// # Errors
    ///
    /// Returns an error naming both variables when either is unset or empty.
    fn from_env() -> Result<Self> {
        let read = |name| env::var(name).ok().filter(|value| !value.is_empty());
        match (read(OIDC_URL), read(OIDC_TOKEN)) {
            (Some(url), Some(token)) => Ok(Self { url, token }),
            _ => Err(anyhow!(
                "keyless signing needs the job's OIDC token, and {OIDC_URL} or {OIDC_TOKEN} is unset: run on GitHub Actions with `id-token: write`, or sign with {KEY}"
            )),
        }
    }
}

impl Context {
    /// The context of this process: the key from [`KEY`] when it is set, and
    /// then `pubkey`, the config's `packslip.pubkey`, to verify the bundle
    /// with. It also takes packslip from `PATH`, the temporary directory under
    /// `RUNNER_TEMP` (else the system one), the repository from
    /// [`crate::forge::repo`], and `GITHUB_SERVER_URL` and `GITHUB_API_URL`
    /// (else github.com). The token is `GITHUB_TOKEN` or `GH_TOKEN`.
    ///
    /// # Errors
    ///
    /// Returns an error, before any request to GitHub, when [`KEY`] contains
    /// only whitespace, since a blank secret would silently sign keyless, or
    /// when no packslip executable is on `PATH`. It also returns one when
    /// [`KEY`] is set and `pubkey` is not, since the bundle could not be
    /// verified, when the packslip is signed keyless and
    /// `ACTIONS_ID_TOKEN_REQUEST_URL` or `ACTIONS_ID_TOKEN_REQUEST_TOKEN` is
    /// unset, or when the repository does not resolve.
    pub fn from_env(root: &Path, pubkey: Option<&str>) -> Result<Self> {
        let key = env::var(KEY).ok().filter(|key| !key.is_empty());
        ensure!(
            key.as_ref().is_none_or(|key| !key.trim().is_empty()),
            "{KEY} is blank: set it to the text of the key file `packslip keygen` wrote, or unset it to sign keyless"
        );
        let packslip = find_program(&env::var_os("PATH").unwrap_or_default())?;
        let pubkey = key
            .is_some()
            .then(|| {
                pubkey.map(|line| line.trim().to_owned()).with_context(|| {
                    "packslip.pubkey is unset: set it to the line of the release.pub that `packslip keygen` wrote, so the signed bundle can be verified"
                })
            })
            .transpose()?;
        let oidc = key.is_none().then(OidcRequest::from_env).transpose()?;
        let temp = env::var_os("RUNNER_TEMP")
            .filter(|dir| !dir.is_empty())
            .map_or_else(env::temp_dir, PathBuf::from);
        Ok(Self {
            key,
            pubkey,
            packslip,
            temp,
            repo: crate::forge::repo(root)?,
            server: env_or("GITHUB_SERVER_URL", "https://github.com"),
            api: env_or("GITHUB_API_URL", "https://api.github.com"),
            token: release::env_token(),
            oidc,
        })
    }
}

/// Every field but the key, the token and the OIDC request, which print as
/// `<set>`.
impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("key", &self.key.as_ref().map(|_| "<set>"))
            .field("pubkey", &self.pubkey)
            .field("packslip", &self.packslip)
            .field("temp", &self.temp)
            .field("repo", &self.repo)
            .field("server", &self.server)
            .field("api", &self.api)
            .field("token", &self.token.as_ref().map(|_| "<set>"))
            .field("oidc", &self.oidc.as_ref().map(|_| "<set>"))
            .finish()
    }
}

/// `name` when it is set and not empty, else `default`, with no trailing
/// slash.
fn env_or(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

/// Where a signed tarball came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Source {
    /// Built by this run, in `--assets-dir`.
    Built,
    /// Downloaded from the draft Release, which an earlier run uploaded it to.
    Draft,
}

impl Source {
    /// The word the report shows.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Built => "built",
            Self::Draft => "draft",
        }
    }
}

/// One tarball the packslip lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Artifact {
    /// The file name, which the Release serves it under.
    pub name: String,
    /// The SHA-256 of the file, in lowercase hex.
    pub sha256: String,
    /// Where the file came from.
    pub source: Source,
    /// Where the file is on disk for this run.
    #[serde(skip)]
    path: PathBuf,
    /// The target's table, which the release.toml entry carries.
    #[serde(skip)]
    table: ArtifactTable,
}

/// What `release packslip` wrote.
#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Signed {
    /// The bundle, `packslip.sigstore.json` in `--assets-dir`.
    pub bundle: String,
    /// The tarballs it lists, by file name.
    pub artifacts: Vec<Artifact>,
}

/// Sign `request`'s tarballs into `packslip.sigstore.json` in its
/// `assets_dir`, keyless or with the key of `context`.
///
/// It downloads each declared tarball the directory lacks from the draft,
/// writes the release.toml, and links each tarball's GitHub build provenance
/// by its digest unless `attest` is `false`. The key file, the release.toml,
/// and nothing else live in a temporary directory that is removed when `run`
/// returns, whatever the outcome.
///
/// # Errors
///
/// Returns an error when:
///
/// - the temporary directory, the key file, or the release.toml cannot be
///   written, or the manifest cannot be read or is not TOML;
/// - a tarball is neither in `assets_dir` nor on the draft, or the draft cannot
///   be read without a token;
/// - a download fails, or does not match the digest GitHub reports;
/// - keyless, the job's OIDC token cannot be requested, or names no
///   `job_workflow_ref`;
/// - `packslip create` fails, or writes no bundle;
/// - `packslip verify` rejects the bundle, or the signed statement lacks a key
///   that a target's `packslip.requires` sets.
pub fn run(request: &Request<'_>, context: &Context) -> Result<Signed> {
    let work = tempfile::Builder::new()
        .prefix("verctl-packslip-")
        .tempdir_in(&context.temp)
        .with_context(|| format!("create a temporary directory in {}", context.temp.display()))?;
    let key = context
        .key
        .as_deref()
        .map(|text| write_key(&work, text))
        .transpose()?;
    let artifacts = gather(request, context)?;
    let release_toml = work.path().join(RELEASE_TOML);
    fs::write(&release_toml, release_toml_text(request, &artifacts)?)
        .with_context(|| release_toml.display().to_string())?;
    let identity = context
        .oidc
        .as_ref()
        .map(|oidc| signer_identity(oidc, &context.server))
        .transpose()?;
    let create = create_argv(request, context, key.as_deref(), &release_toml, &artifacts)?;
    process::run_inherit(&create, TIMEOUT).context("packslip create")?;
    let bundle = request.assets_dir.join(assets::BUNDLE);
    ensure!(
        bundle.is_file(),
        "packslip create wrote no {}",
        bundle.display()
    );
    let verify = verify_argv(context, &bundle, identity.as_deref())?;
    let report = process::run_limited(&verify, &[], TIMEOUT).context("packslip verify")?;
    ensure_recorded(request.tarballs, &report)?;
    Ok(Signed {
        bundle: bundle.display().to_string(),
        artifacts,
    })
}

/// Every declared tarball, in the plan's order, each in `assets_dir`.
///
/// A tarball the directory lacks is downloaded from the draft, where a rerun
/// finds the targets an earlier run uploaded. Only a tarball this run could
/// not build is looked for there, so a run that built them all reads nothing
/// from GitHub.
fn gather(request: &Request<'_>, context: &Context) -> Result<Vec<Artifact>> {
    let lacking: Vec<&str> = request
        .tarballs
        .iter()
        .map(|declared| declared.name.as_str())
        .filter(|name| !request.assets_dir.join(name).is_file())
        .collect();
    if !lacking.is_empty() {
        fetch(request, context, &lacking)?;
    }
    request
        .tarballs
        .iter()
        .map(|declared| {
            let path = request.assets_dir.join(&declared.name);
            Ok(Artifact {
                name: declared.name.clone(),
                sha256: sha256(&path)?,
                source: if lacking.contains(&declared.name.as_str()) {
                    Source::Draft
                } else {
                    Source::Built
                },
                path,
                table: declared.table.clone(),
            })
        })
        .collect()
}

/// Download `lacking` from the draft of `request.tag` into a dot-named folder
/// in `assets_dir`, check each file against the digest GitHub reports for it,
/// and only then move them all up into `assets_dir`, so a mismatch leaves no
/// tarball there. The folder is inside `assets_dir` so the move never crosses
/// a file system, and it is removed whatever the outcome.
fn fetch(request: &Request<'_>, context: &Context, lacking: &[&str]) -> Result<()> {
    let token = context.token.as_deref().with_context(|| {
        format!(
            "{} are not in {}, so the draft {} may contain them, and reading it needs GITHUB_TOKEN or GH_TOKEN",
            lacking.join(", "),
            request.assets_dir.display(),
            request.tag
        )
    })?;
    let uploaded = github::uploaded_assets(token, &context.repo, request.tag)?;
    let absent: Vec<&str> = lacking
        .iter()
        .copied()
        .filter(|name| !uploaded.iter().any(|existing| existing == name))
        .collect();
    ensure!(
        absent.is_empty(),
        "{} are neither in {} nor on the draft {}",
        absent.join(", "),
        request.assets_dir.display(),
        request.tag
    );
    fs::create_dir_all(request.assets_dir)
        .with_context(|| request.assets_dir.display().to_string())?;
    let staging = tempfile::Builder::new()
        .prefix(DOWNLOAD_DIR_PREFIX)
        .tempdir_in(request.assets_dir)
        .with_context(|| format!("create a folder in {}", request.assets_dir.display()))?;
    let downloads = github::download_release_assets(
        token,
        &context.repo,
        request.tag,
        lacking,
        staging.path(),
    )?;
    for downloaded in &downloads {
        let sha256 = sha256(&downloaded.path)?;
        ensure!(
            downloaded.sha256 == sha256,
            "{} from the draft {} hashes to {sha256}, not the {} GitHub reports",
            downloaded.name,
            request.tag,
            downloaded.sha256
        );
    }
    for downloaded in downloads {
        let target = request.assets_dir.join(&downloaded.name);
        fs::rename(&downloaded.path, &target).with_context(|| {
            format!("move {} to {}", downloaded.path.display(), target.display())
        })?;
    }
    Ok(())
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
fn verify_argv(context: &Context, bundle: &Path, identity: Option<&str>) -> Result<Vec<String>> {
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
fn signer_identity(oidc: &OidcRequest, server: &str) -> Result<String> {
    let workflow_ref = github::block(workflow_ref(oidc))?;
    Ok(format!("{server}/{workflow_ref}"))
}

/// The `job_workflow_ref` claim of the token `oidc` issues.
async fn workflow_ref(oidc: &OidcRequest) -> Result<String> {
    #[derive(Deserialize)]
    struct Issued {
        value: String,
    }
    #[derive(Deserialize)]
    struct Claims {
        job_workflow_ref: String,
    }
    let http = reqwest::Client::builder()
        .user_agent(format!("verctl/{}", env!("CARGO_PKG_VERSION")))
        .timeout(OIDC_TIMEOUT)
        .build()
        .context("HTTP client")?;
    let separator = if oidc.url.contains('?') { '&' } else { '?' };
    let response = http
        .get(format!("{}{separator}audience={OIDC_AUDIENCE}", oidc.url))
        .bearer_auth(&oidc.token)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(reqwest::Error::without_url)
        .with_context(|| format!("request the OIDC token from {OIDC_URL}"))?;
    let body = response
        .bytes()
        .await
        .map_err(reqwest::Error::without_url)
        .with_context(|| format!("read the OIDC token from {OIDC_URL}"))?;
    let issued: Issued = serde_json::from_slice(&body)
        .ok()
        .with_context(|| format!("the answer of {OIDC_URL} has no OIDC token"))?;
    let payload = issued
        .value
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
fn ensure_recorded(tarballs: &[Declared], report: &str) -> Result<()> {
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

/// The packslip executable in `path`, a `PATH` value: the first directory
/// that contains an executable file named `packslip`.
///
/// # Errors
///
/// Returns an error naming the served `ver` task, which installs packslip,
/// when no directory contains one.
pub(crate) fn find_program(path: &OsStr) -> Result<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join(PROGRAM))
        .find(|candidate| is_executable(candidate))
        .with_context(|| {
            format!(
                "{PROGRAM} is not on PATH: run `release packslip` through `mise run ver`, whose task installs it, or install packslip"
            )
        })
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Write `key` into `work` as a file only this user can read, and return
/// its path. A key without a final newline gets one, as a key file has.
fn write_key(work: &TempDir, key: &str) -> Result<PathBuf> {
    let path = work.path().join(KEY_FILE);
    let mut file = private_file(&path).with_context(|| path.display().to_string())?;
    file.write_all(key.as_bytes())
        .and_then(|()| {
            if key.ends_with('\n') {
                Ok(())
            } else {
                file.write_all(b"\n")
            }
        })
        .with_context(|| path.display().to_string())?;
    Ok(path)
}

/// A new file at `path` with mode `0600` on Unix, refused when one exists.
fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// The SHA-256 of the file at `path`, in lowercase hex.
fn sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| path.display().to_string())?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher).with_context(|| path.display().to_string())?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// `path` as UTF-8, which every argv verctl runs is.
fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("{} is not UTF-8", path.display()))
}

/// The release.toml `packslip create` reads: the repository's manifest, or
/// `bin` alone when it names none, then an `[[artifact]]` entry for each
/// tarball with its path and its target's table.
fn release_toml_text(request: &Request<'_>, artifacts: &[Artifact]) -> Result<String> {
    let mut document = if let Some(path) = request.manifest {
        config::read_packslip_manifest(path, path)?
    } else {
        let mut document = DocumentMut::new();
        document["bin"] = toml_edit::value(Array::from_iter([request.bin]));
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
fn create_argv(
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

#[cfg(test)]
mod tests;
