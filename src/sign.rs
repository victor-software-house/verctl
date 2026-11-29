//! `release sign`: sign a release's packslip with a key, and record no
//! transparency-log entry, for a private repository.
//!
//! A keyless signature writes the organization, repository, workflow and tag
//! to the public Sigstore log. [`run`] signs with the secret key that
//! `packslip keygen` wrote instead, and passes `--no-log`, so nothing about
//! the release leaves GitHub. Consumers pin the matching public key and accept
//! the missing log entry.
//!
//! The key text comes only from [`KEY`], never from argv, and reaches packslip
//! only as a file of mode `0600` in a temporary directory. That directory is
//! removed on every return path. On GitHub Actions it sits under
//! `RUNNER_TEMP`, which the runner empties at the end of the job. A process
//! that aborts therefore leaves no key behind on the runner either.
//!
//! The arguments are the ones the [packslip action] passes for a keyless
//! signature, plus [`--key` and `--no-log`][create].
//!
//! [packslip action]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/action.yml
//! [create]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/src/main.rs

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fmt};

use anyhow::{Context as _, Result, bail, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::github::{self, Repo};
use crate::{assets, process, release};

/// The variable `release sign` reads the secret key text from: the text of
/// the key file `packslip keygen` writes. No flag takes it, so it never
/// reaches an argv, and no command verctl starts inherits it.
pub const KEY: &str = "VERCTL_PACKSLIP_KEY";

/// The packslip executable `release sign` runs from `PATH`.
const PROGRAM: &str = "packslip";

/// How long `packslip create` may run. It hashes every tarball and reads the
/// executables inside each one; recent releases sign in seconds.
const TIMEOUT: Duration = Duration::from_mins(10);

/// The file name of the key inside the temporary directory.
const KEY_FILE: &str = "packslip.key";

/// What `release sign` signs: the values the release workflow's plan writes.
#[derive(Debug)]
pub struct Request<'a> {
    /// The packslip manifest, a release.toml, from the directory verctl runs
    /// in.
    pub manifest: &'a Path,
    /// The release tag, such as `v1.2.0`.
    pub tag: &'a str,
    /// The version the packslip records, such as `1.2.0`.
    pub version: &'a str,
    /// The commit the release is made at.
    pub commit: &'a str,
    /// The tarballs the draft Release already holds, which `run` downloads
    /// and signs with the ones in `assets_dir`.
    pub uploaded: &'a [String],
    /// The directory holding this run's tarballs, where the bundle is
    /// written.
    pub assets_dir: &'a Path,
}

/// What `release sign` takes from outside the request: the key, the packslip
/// executable, where the temporary directory goes, and the GitHub repository.
pub struct Context {
    /// The secret key text.
    key: String,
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
    /// The token that reads the draft, needed only when it holds tarballs.
    token: Option<String>,
}

impl Context {
    /// The context of this process: the key from [`KEY`], packslip from
    /// `PATH`, the temporary directory under `RUNNER_TEMP` (else the system
    /// one), the repository from [`github::repo`], `GITHUB_SERVER_URL` and
    /// `GITHUB_API_URL` (else github.com), and `GITHUB_TOKEN` or
    /// `GH_TOKEN`.
    ///
    /// # Errors
    ///
    /// Returns an error, before any request to GitHub, when [`KEY`] is unset
    /// or empty, or when no packslip executable is on `PATH`. It also
    /// returns one when the repository does not resolve.
    pub fn from_env(root: &Path) -> Result<Self> {
        let key = env::var(KEY)
            .ok()
            .filter(|key| !key.trim().is_empty())
            .with_context(|| {
                format!(
                    "{KEY} is unset: set it to the text of the key file `packslip keygen` wrote"
                )
            })?;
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
            .field("key", &"<set>")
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
}

/// What `release sign` wrote.
#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Signed {
    /// The bundle, `packslip.sigstore.json` in `--assets-dir`.
    pub bundle: String,
    /// The tarballs it lists, by file name.
    pub artifacts: Vec<Artifact>,
}

/// Sign `request`'s tarballs into `packslip.sigstore.json` in its
/// `assets_dir`, with the key and no transparency-log entry.
///
/// It lists the `.tar.gz` files in `assets_dir`, downloads the ones
/// `uploaded` names from the draft, and links each one's GitHub build
/// provenance by its digest, as the packslip action does. The key file and
/// the downloads live in a temporary directory that is removed when `run`
/// returns, whatever the outcome.
///
/// # Errors
///
/// Returns an error when:
///
/// - the temporary directory or the key file cannot be written;
/// - `assets_dir` cannot be read;
/// - a download fails, or does not match the digest GitHub reports;
/// - there is no tarball to sign, or two tarballs share a name;
/// - `packslip create` fails, or writes no bundle.
pub fn run(request: &Request<'_>, context: &Context) -> Result<Signed> {
    let work = tempfile::Builder::new()
        .prefix("verctl-sign-")
        .tempdir_in(&context.temp)
        .with_context(|| format!("create a temporary directory in {}", context.temp.display()))?;
    let key = write_key(&work, &context.key)?;
    let mut artifacts = built(request.assets_dir)?;
    artifacts.extend(drafted(request, context, &work)?);
    ensure!(
        !artifacts.is_empty(),
        "no tarball to sign: {} holds no .tar.gz and the draft holds none",
        request.assets_dir.display()
    );
    let mut names = BTreeSet::new();
    for artifact in &artifacts {
        ensure!(
            names.insert(artifact.name.as_str()),
            "{} is both in {} and on the draft {}",
            artifact.name,
            request.assets_dir.display(),
            request.tag
        );
    }
    let create = create_argv(request, context, &key, &artifacts)?;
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

/// The packslip executable in `path`, a `PATH` value: the first directory
/// that holds an executable file named `packslip`.
///
/// # Errors
///
/// Returns an error naming the served `ver` task, which installs packslip,
/// when no directory holds one.
pub(crate) fn find_program(path: &OsStr) -> Result<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join(PROGRAM))
        .find(|candidate| is_executable(candidate))
        .with_context(|| {
            format!(
                "{PROGRAM} is not on PATH: run `release sign` through `mise run ver`, whose task installs it, or install packslip"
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

/// The `.tar.gz` files in `dir`, by name, as the packslip action's
/// `artifacts` glob lists them.
fn built(dir: &Path) -> Result<Vec<Artifact>> {
    let mut artifacts = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let path = entry.with_context(|| dir.display().to_string())?.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if name.ends_with(".tar.gz") && path.is_file() {
            artifacts.push(Artifact {
                name: name.to_owned(),
                sha256: sha256(&path)?,
                source: Source::Built,
                path,
            });
        }
    }
    artifacts.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(artifacts)
}

/// The tarballs `request.uploaded` names, downloaded from the draft into
/// `work`. Each must match the digest GitHub reports for it, when it reports
/// one.
fn drafted(request: &Request<'_>, context: &Context, work: &TempDir) -> Result<Vec<Artifact>> {
    let names: Vec<&str> = request
        .uploaded
        .iter()
        .map(String::as_str)
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let token = context.token.as_deref().with_context(|| {
        format!(
            "the draft {} holds tarballs to sign, and reading it needs GITHUB_TOKEN or GH_TOKEN",
            request.tag
        )
    })?;
    let dir = work.path().join("draft");
    fs::create_dir(&dir).with_context(|| dir.display().to_string())?;
    github::download_release_assets(token, &context.repo, request.tag, &names, &dir)?
        .into_iter()
        .map(|downloaded| {
            let sha256 = sha256(&downloaded.path)?;
            if let Some(reported) = downloaded.sha256
                && reported != sha256
            {
                bail!(
                    "{} from the draft {} hashes to {sha256}, not the {reported} GitHub reports",
                    downloaded.name,
                    request.tag
                );
            }
            Ok(Artifact {
                name: downloaded.name,
                sha256,
                source: Source::Draft,
                path: downloaded.path,
            })
        })
        .collect()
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

/// The `packslip create` argv: the manifest, the key with no log entry, the
/// release's identity and URLs, one `--provenance` per tarball, the output
/// directory, then the tarballs after `--`.
fn create_argv(
    request: &Request<'_>,
    context: &Context,
    key: &Path,
    artifacts: &[Artifact],
) -> Result<Vec<String>> {
    let repo = format!("{}/{}", context.repo.owner, context.repo.name);
    let server = &context.server;
    let tag = request.tag;
    let mut argv = vec![
        utf8(&context.packslip)?.to_owned(),
        "create".to_owned(),
        "--manifest".to_owned(),
        utf8(request.manifest)?.to_owned(),
        "--key".to_owned(),
        utf8(key)?.to_owned(),
        "--no-log".to_owned(),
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
    ];
    for artifact in artifacts {
        argv.push("--provenance".to_owned());
        argv.push(format!(
            "{name}={api}/repos/{repo}/attestations/sha256:{sha256}",
            name = artifact.name,
            api = context.api,
            sha256 = artifact.sha256
        ));
    }
    argv.push("--".to_owned());
    for artifact in artifacts {
        argv.push(utf8(&artifact.path)?.to_owned());
    }
    Ok(argv)
}

#[cfg(test)]
mod tests;
