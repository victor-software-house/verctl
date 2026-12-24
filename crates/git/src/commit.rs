use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::path::{self, Component, Path, PathBuf};
use std::{env, iter};

use anyhow::{Context, Error, Result};
use ctl_core::forge::Token;
use ctl_core::forge::github::git_http_credentials;
use ctl_core::git::{AllowedHosts, HttpAuth, Lease, PushRequest, normalize_host, push_ref};
use gix::actor::Signature;
use gix::date::Time;
use gix::filter::Pipeline;
use gix::index::State;
use gix::objs::Commit;
use gix::objs::tree::EntryKind;
use gix::refs::transaction::PreviousValue;
use verctl_core::env::github_server_url;
use verctl_core::repo::Repo;

use crate::{discover, signing};

/// What [`commit_branch_and_push`] did: `Empty` when the tree was unchanged.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches both outcomes
/// exhaustively.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum PushOutcome {
    /// No version files changed.
    Empty,
    /// Branch was updated and pushed.
    Pushed,
}

/// Git tree entry mode for a staged Version PR file, keeping `gix` types
/// private to `verctl-git`.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryMode {
    /// Regular file (`100644`).
    Regular,
    /// Executable file (`100755`).
    Executable,
    /// Symbolic link (`120000`).
    Symlink,
}

impl EntryMode {
    const fn from_gix(kind: EntryKind) -> Option<Self> {
        match kind {
            EntryKind::Blob => Some(Self::Regular),
            EntryKind::BlobExecutable => Some(Self::Executable),
            EntryKind::Link => Some(Self::Symlink),
            EntryKind::Tree | EntryKind::Commit => None,
        }
    }
}

/// One working-tree mutation prepared for a Version PR branch commit after
/// applying `.gitattributes` clean filters.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches both variants
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchChange {
    /// Added or modified file/symlink relative to the repository workdir.
    AddOrUpdate {
        /// Repository-relative POSIX path.
        path: String,
        /// Git entry mode (`100644`, `100755`, or `120000`).
        mode: EntryMode,
        /// Clean-filtered file contents (or symlink target bytes).
        contents: Vec<u8>,
        /// Entry mode `HEAD`'s tree carried at `path`, if any.
        ///
        /// GitHub GraphQL `FileAddition` preserves an existing entry's mode on
        /// update and writes new files as `100644`.
        previous_mode: Option<EntryMode>,
    },
    /// Path deleted from the working tree relative to the repository workdir.
    Delete {
        /// Repository-relative POSIX path.
        path: String,
    },
}

/// Filtered Version PR branch changes computed in memory against `HEAD`, ready
/// for either GitHub GraphQL `createCommitOnBranch` or pure-Rust Smart HTTP
/// `git-receive-pack`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PreparedBranchCommit {
    /// Full hex SHA of `HEAD` (the commit the Version PR branches from).
    pub parent_sha: String,
    /// Clean-filtered additions, updates, and deletions.
    pub changes: Vec<BranchChange>,
}

impl PreparedBranchCommit {
    /// Whether every change can be represented losslessly by GitHub's GraphQL
    /// `createCommitOnBranch` `FileAddition` / `FileDeletion` inputs.
    ///
    /// Returns `false` for any `120000` symlink, any new `100755` executable,
    /// or any update whose mode differs from `HEAD` (such as `100755` or
    /// `120000` replaced by `100644`).
    #[must_use]
    pub fn is_github_graphql_eligible(&self) -> bool {
        self.changes.iter().all(|change| match change {
            BranchChange::Delete { path: _ } => true,
            BranchChange::AddOrUpdate {
                path: _,
                mode,
                contents: _,
                previous_mode,
            } => match mode {
                EntryMode::Regular => matches!(previous_mode, None | Some(EntryMode::Regular)),
                EntryMode::Executable => matches!(previous_mode, Some(EntryMode::Executable)),
                EntryMode::Symlink => false,
            },
        })
    }
}

/// Computes the `.gitattributes`-filtered changes for `paths` on top of `HEAD`
/// without mutating refs, the index, or the working tree.
///
/// Returns `Ok(None)` when applying `paths` leaves `HEAD`'s tree unchanged.
///
/// # Errors
///
/// Returns an error when `root` is outside a git repository, HEAD has no
/// commit, or any path escapes the workdir or cannot be filtered.
pub fn prepare_branch_changes(
    root: &Path,
    paths: &[PathBuf],
) -> Result<Option<PreparedBranchCommit>> {
    let repo = discover(root).context("open git repository")?;
    let workdir = absolute_workdir(&repo)?;
    let parent = repo.head_commit().context("HEAD commit")?;
    let parent_tree_id = parent.tree_id().context("HEAD tree")?.detach();
    let parent_tree = parent.tree().context("HEAD tree")?;
    let mut editor = repo.edit_tree(parent_tree_id).context("edit HEAD tree")?;
    let (mut filters, index) = repo
        .filter_pipeline(None)
        .context("load the .gitattributes filters")?;

    let mut changes_by_path: BTreeMap<String, BranchChange> = BTreeMap::new();
    for path in paths {
        let rel = workdir_rel(&workdir, path)?;
        let name = rel
            .to_str()
            .with_context(|| format!("path is not UTF-8: {}", rel.display()))?
            .to_owned();
        let abs = workdir.join(&rel);
        let parent_entry = parent_tree.lookup_entry_by_path(&rel).ok().flatten();
        if abs.symlink_metadata().is_ok() {
            let (kind, contents) = worktree_entry(&mut filters, &index, &abs, &rel)?;
            let blob = repo
                .write_blob(&contents)
                .with_context(|| format!("git add {name}"))?;
            editor
                .upsert(&name, kind, blob)
                .with_context(|| format!("git add {name}"))?;
            let unchanged = parent_entry.as_ref().is_some_and(|entry| {
                entry.mode().kind() == kind && entry.object_id() == blob.detach()
            });
            if unchanged {
                changes_by_path.remove(&name);
                continue;
            }
            let previous_mode =
                parent_entry.and_then(|entry| EntryMode::from_gix(entry.mode().kind()));
            let mode = EntryMode::from_gix(kind)
                .with_context(|| format!("unsupported tree entry kind for {name}"))?;
            changes_by_path.insert(
                name.clone(),
                BranchChange::AddOrUpdate {
                    path: name,
                    mode,
                    contents,
                    previous_mode,
                },
            );
        } else {
            editor
                .remove(&name)
                .with_context(|| format!("git rm {name}"))?;
            if parent_entry.is_some() {
                changes_by_path.insert(name.clone(), BranchChange::Delete { path: name });
            } else {
                changes_by_path.remove(&name);
            }
        }
    }

    let tree = editor.write().context("write tree")?.detach();
    if tree == parent_tree_id {
        return Ok(None);
    }
    Ok(Some(PreparedBranchCommit {
        parent_sha: parent.id().to_string(),
        changes: changes_by_path.into_values().collect(),
    }))
}

/// Commits `paths` onto `branch` without moving HEAD, then force-pushes
/// `branch` to `github` over HTTPS with `token` via pure-Rust Git Smart HTTP
/// (`git-receive-pack`).
///
/// When `paths` leave the tree unchanged, nothing is pushed and the result is
/// [`PushOutcome::Empty`].
///
/// # Errors
///
/// Returns an error when:
///
/// - `root` is not inside a git repository;
/// - the repository has no workdir, or HEAD names no commit;
/// - a path lies outside the workdir, is not UTF-8, or cannot be read or
///   filtered;
/// - signing (when `commit.gpgsign = true`), writing the commit, or updating
///   the branch ref fails;
/// - the Smart HTTP `git-receive-pack` push fails or times out.
pub fn commit_branch_and_push(
    root: &Path,
    branch: &str,
    message: &str,
    token: &str,
    github: &Repo,
    paths: &[PathBuf],
) -> Result<PushOutcome> {
    let repo = discover(root).context("open git repository")?;
    let workdir = absolute_workdir(&repo)?;
    let parent = repo.head_commit().context("HEAD commit")?;
    let Some(oid) = write_commit_on_branch(&repo, &workdir, &parent, branch, message, paths)?
    else {
        return Ok(PushOutcome::Empty);
    };
    let url = crate::github_https_url(&format!("{}/{}", github.owner, github.name));
    push_branch(&repo, &url, branch, oid, token)?;
    Ok(PushOutcome::Pushed)
}

/// Force-pushes `new_oid` to `refs/heads/{branch}` at `url` over Git Smart HTTP
/// v1 (`git-receive-pack`) through `ctl-git` with GitHub `x-access-token` Basic
/// authentication.
pub(crate) fn push_branch(
    repo: &gix::Repository,
    url: &str,
    branch: &str,
    new_oid: gix::ObjectId,
    token: &str,
) -> Result<()> {
    let mut allowed_hosts = AllowedHosts::new(["github.com"]);
    if let Some(host) = extract_url_host(&github_server_url()) {
        allowed_hosts = allowed_hosts.with_host(&host);
    }
    if let Some(loopback) = parse_loopback_http_host(url) {
        allowed_hosts = allowed_hosts
            .with_host(&loopback)
            .allow_insecure_loopback_http();
    }

    let secret_token = Token::new(token);
    let (username, secret) = git_http_credentials(&secret_token);
    let auth = HttpAuth::basic(username, secret);
    let ref_name = format!("refs/heads/{branch}");
    let request = PushRequest::builder()
        .repo(repo)
        .remote_url(url)
        .ref_name(&ref_name)
        .new_oid(new_oid)
        .lease(Lease::Unconditional)
        .auth(&auth)
        .allowed_hosts(&allowed_hosts)
        .user_agent(format!("verctl/{}", env!("CARGO_PKG_VERSION")))
        .build();
    push_ref(&request).map(|_| ()).map_err(Error::new)
}

fn extract_url_host(raw: &str) -> Option<String> {
    let (_, rest) = raw.trim().split_once("://")?;
    let authority = rest.split('/').next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = normalize_host(host_port);
    (!host.is_empty()).then_some(host)
}

fn parse_loopback_http_host(raw: &str) -> Option<String> {
    let rest = raw.trim().strip_prefix("http://")?;
    let authority = rest.split('/').next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = normalize_host(host_port);
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1").then_some(host)
}

/// The working tree as an absolute path. gix reports it as it was discovered,
/// so a repository found from `.` has `.` for a workdir, and no path would
/// strip that prefix.
pub(crate) fn absolute_workdir(repo: &gix::Repository) -> Result<PathBuf> {
    let workdir = repo.workdir().context("repository has no workdir")?;
    path::absolute(workdir).with_context(|| format!("resolve the workdir {}", workdir.display()))
}

/// Force-pushes local `refs/heads/{branch}` in `repo_dir` to `url` over
/// pure-Rust Git Smart HTTP (`git-receive-pack`).
#[cfg(test)]
pub(crate) fn push(repo_dir: &Path, url: &str, branch: &str, token: &str) -> Result<()> {
    let repo = discover(repo_dir).context("open git repository for push")?;
    let mut reference = repo
        .find_reference(&format!("refs/heads/{branch}"))
        .with_context(|| format!("find local branch refs/heads/{branch}"))?;
    let commit = reference
        .peel_to_commit()
        .with_context(|| format!("peel refs/heads/{branch} to commit"))?;
    push_branch(&repo, url, branch, commit.id().detach(), token)
}

/// Writes a commit that starts from `parent`'s tree and takes `paths` from the
/// working tree, signs it when `commit.gpgsign = true`, then points `branch` at
/// it. HEAD, the index, and the working tree are left alone, because the tree
/// is edited in memory. `None` when the tree is unchanged.
///
/// A path missing from the working tree is removed from the tree. Each file
/// passes through the `.gitattributes` clean filters first, as `git add` runs
/// them. So `text` normalization and Large File Storage (LFS) pointers match
/// what git would store.
pub(crate) fn write_commit_on_branch(
    repo: &gix::Repository,
    workdir: &Path,
    parent: &gix::Commit<'_>,
    branch: &str,
    message: &str,
    paths: &[PathBuf],
) -> Result<Option<gix::ObjectId>> {
    let parent_tree = parent.tree_id().context("HEAD tree")?.detach();
    let mut editor = repo.edit_tree(parent_tree).context("edit HEAD tree")?;
    let (mut filters, index) = repo
        .filter_pipeline(None)
        .context("load the .gitattributes filters")?;
    for path in paths {
        let rel = workdir_rel(workdir, path)?;
        let name = rel
            .to_str()
            .with_context(|| format!("path is not UTF-8: {}", rel.display()))?
            .to_owned();
        let abs = workdir.join(&rel);
        if abs.symlink_metadata().is_ok() {
            let (kind, data) = worktree_entry(&mut filters, &index, &abs, &rel)?;
            let blob = repo
                .write_blob(data)
                .with_context(|| format!("git add {name}"))?;
            editor
                .upsert(&name, kind, blob)
                .with_context(|| format!("git add {name}"))?;
        } else {
            editor
                .remove(&name)
                .with_context(|| format!("git rm {name}"))?;
        }
    }
    let tree = editor.write().context("write tree")?.detach();
    if tree == parent_tree {
        return Ok(None);
    }
    let signature = signature(repo);
    let mut commit = Commit {
        tree,
        parents: iter::once(parent.id().detach()).collect(),
        author: signature.clone(),
        committer: signature,
        encoding: None,
        message: message.into(),
        extra_headers: Vec::new(),
    };
    if let Some(gpgsig) = signing::sign_commit_if_configured(repo, &commit)? {
        commit.extra_headers.push(("gpgsig".into(), gpgsig.into()));
    }
    let id = repo.write_object(&commit).context("git commit")?.detach();
    repo.reference(
        format!("refs/heads/{branch}"),
        id,
        PreviousValue::Any,
        "verctl: version packages",
    )
    .context("git commit")?;
    Ok(Some(id))
}

/// The tree entry kind and content for the file at `abs`, which sits at `rel`
/// in the working tree. A symbolic link stores its target. A file stores what
/// the clean `filters` make of it and keeps its executable bit.
fn worktree_entry(
    filters: &mut Pipeline<'_>,
    index: &State,
    abs: &Path,
    rel: &Path,
) -> Result<(EntryKind, Vec<u8>)> {
    let meta = fs::symlink_metadata(abs).with_context(|| abs.display().to_string())?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(abs).with_context(|| abs.display().to_string())?;
        let target = target
            .to_str()
            .with_context(|| format!("link target is not UTF-8: {}", abs.display()))?;
        return Ok((EntryKind::Link, target.as_bytes().to_vec()));
    }
    let file = File::open(abs).with_context(|| abs.display().to_string())?;
    let mut clean = filters
        .convert_to_git(file, rel, index)
        .with_context(|| format!("filter {}", rel.display()))?;
    let mut data = Vec::new();
    Read::read_to_end(&mut clean, &mut data)
        .with_context(|| format!("filter {}", rel.display()))?;
    Ok((blob_entry_mode(&meta), data))
}

#[cfg(unix)]
fn blob_entry_mode(meta: &Metadata) -> EntryKind {
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o111 == 0 {
        EntryKind::Blob
    } else {
        EntryKind::BlobExecutable
    }
}

#[cfg(not(unix))]
fn blob_entry_mode(_meta: &Metadata) -> EntryKind {
    EntryKind::Blob
}

/// `path` relative to the working tree. A relative `path` is taken from the
/// workdir. An absolute one may spell the workdir as given or canonical. The
/// dirty-path check returns canonical paths. The plan keeps the spelling
/// verctl was started with, and a checkout behind a symlink spells them
/// differently.
///
/// Both spellings of the workdir are tried against `path` as given and against
/// `path` with its parent canonicalized. The second try still works for a file
/// that was deleted.
pub(crate) fn workdir_rel(workdir: &Path, path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() { path.to_path_buf() } else { workdir.join(path) };
    let normalized: PathBuf = absolute
        .components()
        .filter(|component| !matches!(component, Component::CurDir))
        .collect();
    let workdirs = [Some(workdir.to_path_buf()), workdir.canonicalize().ok()];
    let through_parent = normalized
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .zip(normalized.file_name())
        .map(|(parent, name)| parent.join(name));
    let paths = [Some(normalized.clone()), through_parent];
    paths
        .iter()
        .flatten()
        .find_map(|path| {
            workdirs
                .iter()
                .flatten()
                .find_map(|workdir| path.strip_prefix(workdir).ok())
        })
        .map(Path::to_path_buf)
        .with_context(|| format!("path outside workdir: {}", normalized.display()))
}

/// Who the Version PR commit is by: `user.name` and `user.email` when the
/// repository's git config sets both, else the [`fallback_identity`].
fn signature(repo: &gix::Repository) -> Signature {
    let time = Time::now_local_or_utc();
    let config = repo.config_snapshot();
    if let (Some(name), Some(email)) = (config.string("user.name"), config.string("user.email")) {
        return Signature { name, email, time };
    }
    let (name, email) = fallback_identity();
    Signature {
        name: name.into(),
        email: email.into(),
        time,
    }
}

/// Fallback author identity when git config sets none (`GIT_AUTHOR_NAME` or
/// `GITHUB_ACTOR`, else `verctl`, with `GIT_AUTHOR_EMAIL` or GitHub noreply).
pub(crate) fn fallback_identity() -> (String, String) {
    let name = env::var("GIT_AUTHOR_NAME")
        .or_else(|_| env::var("GITHUB_ACTOR"))
        .unwrap_or_else(|_| "verctl".into());
    let email =
        env::var("GIT_AUTHOR_EMAIL").unwrap_or_else(|_| format!("{name}@users.noreply.github.com"));
    (name, email)
}
