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

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fmt};

use anyhow::{Context as _, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table};

use crate::assets::{self, AssetsPlan};
use crate::config::{self, Attest, Config};
use crate::github::{self, Repo};
use crate::{process, release};

/// The variable `release packslip` reads the secret key text from: the text
/// of the key file `packslip keygen` writes. No flag takes it, so it never
/// reaches an argv, and no command verctl starts inherits it. Unset or empty,
/// the packslip is signed keyless.
pub const KEY: &str = "VERCTL_PACKSLIP_KEY";

/// The packslip executable `release packslip` runs from `PATH`.
const PROGRAM: &str = "packslip";

/// How long `packslip create` may run. It hashes every tarball and reads the
/// executables inside each one; recent releases sign in seconds.
const TIMEOUT: Duration = Duration::from_mins(10);

/// The file name of the key inside the temporary directory.
const KEY_FILE: &str = "packslip.key";

/// The file name of the release.toml inside the temporary directory.
const RELEASE_TOML: &str = "release.toml";

/// One tarball the Release declares, and what its target adds to the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    /// The file name, which the Release serves it under.
    pub name: String,
    /// The target's `packslip` table, copied unread into the entry.
    pub table: Option<serde_json::Map<String, serde_json::Value>>,
}

/// The tarballs `plan` declares, in its order, each with the `packslip`
/// table of the target that builds it.
#[must_use]
pub fn declared(config: &Config, plan: &AssetsPlan) -> Vec<Declared> {
    plan.matrix
        .include
        .iter()
        .map(|row| Declared {
            name: row.asset.clone(),
            table: config
                .assets
                .as_ref()
                .and_then(|assets| assets.targets.get(&row.id))
                .and_then(|target| target.packslip.clone()),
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
}

impl Context {
    /// The context of this process: the key from [`KEY`] when it is set,
    /// packslip from `PATH`, the temporary directory under `RUNNER_TEMP` (else
    /// the system one), the repository from [`github::repo`],
    /// `GITHUB_SERVER_URL` and `GITHUB_API_URL` (else github.com), and
    /// `GITHUB_TOKEN` or `GH_TOKEN`.
    ///
    /// # Errors
    ///
    /// Returns an error, before any request to GitHub, when [`KEY`] contains
    /// only whitespace, since a blank secret would silently sign keyless, or
    /// when no packslip executable is on `PATH`. It also returns one when the
    /// repository does not resolve.
    pub fn from_env(root: &Path) -> Result<Self> {
        let key = env::var(KEY).ok().filter(|key| !key.is_empty());
        ensure!(
            key.as_ref().is_none_or(|key| !key.trim().is_empty()),
            "{KEY} is blank: set it to the text of the key file `packslip keygen` wrote, or unset it to sign keyless"
        );
        let packslip = find_program(&env::var_os("PATH").unwrap_or_default())?;
        let temp = env::var_os("RUNNER_TEMP")
            .filter(|dir| !dir.is_empty())
            .map_or_else(env::temp_dir, PathBuf::from);
        Ok(Self {
            key,
            packslip,
            temp,
            repo: github::repo(root)?,
            server: env_or("GITHUB_SERVER_URL", "https://github.com"),
            api: env_or("GITHUB_API_URL", "https://api.github.com"),
            token: release::env_token(),
        })
    }
}

/// Every field but the key and the token, which print as `<set>`.
impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("key", &self.key.as_ref().map(|_| "<set>"))
            .field("packslip", &self.packslip)
            .field("temp", &self.temp)
            .field("repo", &self.repo)
            .field("server", &self.server)
            .field("api", &self.api)
            .field("token", &self.token.as_ref().map(|_| "<set>"))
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
    table: Option<serde_json::Map<String, serde_json::Value>>,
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
/// - `packslip create` fails, or writes no bundle.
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
    let create = create_argv(request, context, key.as_deref(), &release_toml, &artifacts)?;
    process::run_inherit(&create, TIMEOUT).context("packslip create")?;
    let bundle = request.assets_dir.join(assets::BUNDLE);
    ensure!(
        bundle.is_file(),
        "packslip create wrote no {}",
        bundle.display()
    );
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

/// Download `lacking` from the draft of `request.tag` into `assets_dir`.
/// Each file must match the digest GitHub reports for it.
fn fetch(request: &Request<'_>, context: &Context, lacking: &[&str]) -> Result<()> {
    let token = context.token.as_deref().with_context(|| {
        format!(
            "{} are not in {}, so the draft {} may hold them, and reading it needs GITHUB_TOKEN or GH_TOKEN",
            lacking.join(", "),
            request.assets_dir.display(),
            request.tag
        )
    })?;
    let held = github::uploaded_assets(token, &context.repo, request.tag)?;
    let absent: Vec<&str> = lacking
        .iter()
        .copied()
        .filter(|name| !held.iter().any(|held| held == name))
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
    for downloaded in github::download_release_assets(
        token,
        &context.repo,
        request.tag,
        lacking,
        request.assets_dir,
    )? {
        let sha256 = sha256(&downloaded.path)?;
        ensure!(
            downloaded.sha256 == sha256,
            "{} from the draft {} hashes to {sha256}, not the {} GitHub reports",
            downloaded.name,
            request.tag,
            downloaded.sha256
        );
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
///
/// packslip keeps the entry of a file name the manifest already lists, so an
/// entry the repository wrote for a tarball by hand stays as it wrote it.
fn release_toml_text(request: &Request<'_>, artifacts: &[Artifact]) -> Result<String> {
    let mut document = if let Some(path) = request.manifest {
        fs::read_to_string(path)
            .with_context(|| path.display().to_string())?
            .parse::<DocumentMut>()
            .with_context(|| format!("{} is not TOML", path.display()))?
    } else {
        let mut document = DocumentMut::new();
        document["bin"] = toml_edit::value(Array::from_iter([request.bin]));
        document
    };
    let entries = document
        .entry("artifact")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .context("`artifact` in the manifest is not an array of tables")?;
    for artifact in artifacts {
        let mut entry = Table::new();
        entry.insert("path", toml_edit::value(utf8(&artifact.path)?));
        if let Some(table) = &artifact.table {
            for (key, item) in config::toml_table(table).map_err(anyhow::Error::msg)? {
                entry.insert(&key, item);
            }
        }
        entries.push(entry);
    }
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
