use std::{
    env, fmt, fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use anyhow::{Context, Result, bail, ensure};
use gix::{
    ObjectId,
    bstr::ByteSlice,
    credentials::{helper::Action, protocol::Outcome},
    objs::tree::EntryKind,
    progress::Discard,
    refs::{
        FullName, Target,
        transaction::{PreviousValue, RefEdit},
    },
    remote::{
        Direction,
        fetch::{Shallow, Tags},
        ref_map::Options,
    },
    sec::identity::Credentials,
};
use verctl_core::env::{github_server_url, github_server_url_from};

use crate::{
    branches::{
        candidate_names, default_upstream_commit, env_base_ref, has_origin, origin_head_branch,
        origin_url_of, peel_remote,
    },
    discover,
    merge_base::files_of,
    repo_covering,
    status::project_prefix,
};

/// The commit at the default branch's tip, as a full hex SHA. The branch
/// resolves as for [`crate::files_on_merge_base`]: `origin/HEAD`, or else the
/// first of `candidates` that `origin` has.
///
/// # Errors
///
/// Returns an error when no repository covers `root`, when there is no
/// `origin` remote, or when `origin` has none of those refs.
pub fn default_tip(root: &Path, candidates: &[String]) -> Result<String> {
    let repo = repo_covering(root).with_context(|| {
        format!(
            "cannot resolve the default branch: no git repository covers {}",
            root.display()
        )
    })?;
    let tip = default_upstream_commit(&repo, candidates)?.context(
        "cannot resolve the default branch: there is no `origin` remote; add it and fetch the default branch",
    )?;
    Ok(tip.to_string())
}

/// The URL of the `origin` remote.
///
/// # Errors
///
/// Returns an error when `root` is not inside a git repository, when there is
/// no `origin` remote, or when `origin` has no fetch URL.
pub fn origin_url(root: &Path) -> Result<String> {
    let repo = discover(root).context("open git repository")?;
    let remote = repo.find_remote("origin").context("git remote origin")?;
    let url = remote.url(Direction::Fetch).context("origin has no URL")?;
    Ok(url.to_bstring().to_str_lossy().into_owned())
}

/// The branch `origin/HEAD` points at, or `None` when that ref is unset.
#[must_use]
pub fn upstream_default_branch(root: &Path) -> Option<String> {
    origin_head_branch(&discover(root).ok()?)
}

/// Whether HEAD is off the default-branch history: `None` when the default
/// branch contains HEAD, or why it does not, naming both commits.
///
/// Being off the branch is a finding the caller may allow. A missing fact is
/// not a finding: a proof that cannot run fails and names the missing fact.
/// A check that passed by skipping itself would let a release run from any
/// commit, in exactly the CI shapes where the proof matters.
///
/// Each of these fails:
///
/// - no repository;
/// - no HEAD commit;
/// - no `origin` remote;
/// - an `origin` with no peelable default-tracking ref;
/// - a shallow clone that cannot walk the graph.
///
/// # Errors
///
/// Returns an error when:
///
/// - no repository covers `root`;
/// - HEAD has no commit;
/// - there is no `origin` remote;
/// - resolving the default branch ref fails;
/// - the merge-base cannot be computed, as in a shallow clone.
pub fn off_default_history(root: &Path) -> Result<Option<String>> {
    prove_default_history(root, &candidate_names(env_base_ref().as_deref()))
}

/// Whether `.github/workflows/` at the commit the run executes differs from
/// the default branch's tip.
/// It is `None` when the two trees are the same object, and otherwise names
/// both commits.
///
/// Actions runs the workflows of `GITHUB_SHA`.
/// In a reusable workflow's publish job HEAD is the version commit instead.
/// So the tree compared is the one at `GITHUB_SHA` when that variable names a
/// commit in the repository, and HEAD's otherwise.
///
/// A retry of an old release commit runs its workflows as they were at that
/// commit. Steps or permissions changed since can publish to the registry and
/// then fail to tag, and the registry cannot take a version back.
///
/// Equal tree ids prove equal content, so no file is read. A tree that is
/// missing on both sides counts as equal.
///
/// # Errors
///
/// Returns an error when no repository covers `root`, HEAD has no commit, or
/// the default branch ref is missing or cannot be resolved.
pub fn workflows_differ(root: &Path) -> Result<Option<String>> {
    workflows_differ_at(root, env_run_sha().as_deref())
}

/// [`workflows_differ`] with the run's commit given in place of `GITHUB_SHA`.
pub(crate) fn workflows_differ_at(root: &Path, run_sha: Option<&str>) -> Result<Option<String>> {
    let repo = repo_covering(root).with_context(|| {
        format!(
            "release cannot compare workflows: no git repository covers {}",
            root.display()
        )
    })?;
    let head = repo
        .head_commit()
        .context("release cannot compare workflows: HEAD has no commit")?;
    let (run, label) = run_sha
        .and_then(|sha| find_commit_by_hex(&repo, sha))
        .map_or((head, "HEAD"), |commit| (commit, "GITHUB_SHA"));
    let upstream = default_upstream_commit(&repo, &candidate_names(env_base_ref().as_deref()))?
        .context("release cannot compare workflows: there is no `origin` remote")?;
    let upstream = repo.find_commit(upstream)?;
    let workflows = |commit: &gix::Commit<'_>| -> Result<Option<ObjectId>> {
        Ok(commit
            .tree()?
            .lookup_entry_by_path(WORKFLOWS)?
            .map(|entry| entry.object_id()))
    };
    if workflows(&run)? == workflows(&upstream)? {
        return Ok(None);
    }
    Ok(Some(format!(
        "{WORKFLOWS}/ at {label} {run} differs from the default branch at {upstream}",
        run = run.id(),
        upstream = upstream.id(),
    )))
}

/// The commit a full hex SHA names, or `None` when it is not valid hex or
/// names no commit in the repository.
fn find_commit_by_hex<'repo>(
    repo: &'repo gix::Repository,
    sha: &str,
) -> Option<gix::Commit<'repo>> {
    let id = ObjectId::from_hex(sha.as_bytes()).ok()?;
    repo.find_commit(id).ok()
}

fn env_run_sha() -> Option<String> {
    env::var("GITHUB_SHA")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Where a repository keeps its GitHub Actions workflows.
const WORKFLOWS: &str = ".github/workflows";

/// How to fetch `origin/<branch>` when that ref is missing.
#[non_exhaustive]
pub enum FetchDefault {
    /// `git fetch origin`.
    Origin,
    /// GitHub HTTPS. Credentials are the callback, never the URL.
    GitHub {
        /// Access token for the fetch.
        token: String,
        /// The `owner/name` slug.
        repository: String,
    },
}

/// Prints the repository but never the token, so a logged value leaks no
/// credential.
impl fmt::Debug for FetchDefault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Origin => f.write_str("Origin"),
            Self::GitHub {
                repository,
                token: _,
            } => f
                .debug_struct("GitHub")
                .field("token", &"<redacted>")
                .field("repository", repository)
                .finish(),
        }
    }
}

impl FetchDefault {
    /// `GitHub` when `GITHUB_TOKEN` and `GITHUB_REPOSITORY` are both set and
    /// non-empty, else `Origin`.
    #[must_use]
    pub fn from_env() -> Self {
        match (env::var("GITHUB_TOKEN"), env::var("GITHUB_REPOSITORY")) {
            (Ok(token), Ok(repository)) if !token.is_empty() && !repository.is_empty() => {
                Self::GitHub { token, repository }
            }
            _ => Self::Origin,
        }
    }
}

/// HTTPS URL for an `owner/name` slug on `GITHUB_SERVER_URL` (defaulting to
/// `https://github.com`). No credentials in the URL.
#[must_use]
pub fn github_https_url(repository: &str) -> String {
    github_https_url_on(&github_server_url(), repository)
}

/// HTTPS URL for an `owner/name` slug on `server_url`, with trailing slashes
/// removed. No credentials in the URL.
#[must_use]
pub fn github_https_url_on(server_url: &str, repository: &str) -> String {
    let host = github_server_url_from(Some(server_url));
    format!("{host}/{repository}.git")
}

/// Username GitHub git-over-HTTPS expects. Not an HTTP Bearer scheme.
#[must_use]
pub fn github_git_user() -> &'static str {
    "x-access-token"
}

/// `VERCTL_DEFAULT_BRANCH` only.
///
/// `GITHUB_BASE_REF` is a candidate for `off_default_history` only. It never
/// names a branch to rewrite `origin/HEAD` with.
#[must_use]
pub fn configured_default_branch() -> Option<String> {
    env::var("VERCTL_DEFAULT_BRANCH")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Point `origin/HEAD` at `origin/<branch>`. Fetch that one ref only
/// when it is missing. The fetch gets the branch's history instead of a
/// depth-1 tip, because `off_default_history` walks parents.
///
/// An empty `branch`, no repository, and no `origin` remote are each a no-op.
///
/// # Errors
///
/// Returns an error when:
///
/// - the fetch fails (remote unreachable, credentials rejected, or the branch
///   absent on the remote);
/// - `origin/<branch>` is still missing afterwards;
/// - `origin/HEAD` cannot be updated.
fn origin_repo(root: &Path, branch: &str) -> Option<gix::Repository> {
    (!branch.is_empty())
        .then(|| repo_covering(root))
        .flatten()
        .filter(has_origin)
}

/// Ensure `refs/remotes/origin/HEAD` points at `refs/remotes/origin/<branch>`,
/// fetching `branch` when missing.
///
/// # Errors
///
/// Returns an error if fetching `branch` fails, `origin/<branch>` cannot be
/// resolved, or updating the symbolic ref fails.
pub fn ensure_origin_head(root: &Path, branch: &str, fetch: &FetchDefault) -> Result<()> {
    let Some(repo) = origin_repo(root, branch) else {
        return Ok(());
    };
    let remote_ref = format!("refs/remotes/origin/{branch}");
    if peel_remote(&repo, &remote_ref).is_none() {
        fetch_one_branch(&repo, branch, fetch, Shallow::NoChange)?;
    }
    ensure!(
        peel_remote(&repo, &remote_ref).is_some(),
        "cannot resolve the default branch ({remote_ref} is missing; fetch the default branch)"
    );
    let target = FullName::try_from(remote_ref.as_str())
        .context("point origin/HEAD at the default branch")?;
    let name = FullName::try_from("refs/remotes/origin/HEAD")
        .context("point origin/HEAD at the default branch")?;
    repo.edit_reference(RefEdit::update(
        name,
        Target::Symbolic(target),
        PreviousValue::Any,
        "verctl default branch",
    ))
    .context("point origin/HEAD at the default branch")?;
    Ok(())
}

/// Points at `VERCTL_DEFAULT_BRANCH` only while it is unset: once set,
/// [`ensure_full_history`] has run, and a commit still past the boundary is
/// not on the default branch.
pub(crate) fn shallow_hint() -> &'static str {
    if configured_default_branch().is_some() {
        ""
    } else {
        ", or set VERCTL_DEFAULT_BRANCH so verctl fetches it"
    }
}

/// Fetch the whole history of `origin/<branch>` when the clone is shallow.
///
/// A depth-1 checkout, which is the default of `actions/checkout`, ends at a
/// commit that has no parents. All of these then stop at the boundary:
///
/// - finding the commit that set a version;
/// - finding a tag's commit;
/// - proving HEAD is on the default branch.
///
/// Fetching the default branch without a depth limit removes that boundary for
/// every commit on it, the version commit included.
///
/// A clone that is not shallow, an empty `branch`, no repository, and no
/// `origin` remote are each a no-op. The walks then report the boundary.
///
/// # Errors
///
/// Returns an error when:
///
/// - the shallow boundary cannot be read;
/// - the fetch fails (remote unreachable, credentials rejected, or the branch
///   absent on the remote).
pub fn ensure_full_history(root: &Path, branch: &str, fetch: &FetchDefault) -> Result<()> {
    let Some(repo) = origin_repo(root, branch) else {
        return Ok(());
    };
    if !repo.is_shallow().context("read the shallow boundary")? {
        return Ok(());
    }
    fetch_one_branch(&repo, branch, fetch, Shallow::undo())
}

/// Fetch `origin/<branch>` so a merge-base with HEAD can be computed: when the
/// ref is missing, or when the clone is shallow.
///
/// A pull request checkout from `actions/checkout` contains only the depth-1
/// merge ref, with no `origin/<base>` and a parentless HEAD. Undoing the
/// boundary sends the parents of every commit the clone marks shallow, HEAD
/// included, so the walk from HEAD reaches the base branch.
///
/// A full clone that has the ref, an empty `branch`, no repository, and no
/// `origin` remote are each a no-op.
///
/// # Errors
///
/// Returns an error when:
///
/// - the shallow boundary cannot be read;
/// - the fetch fails (remote unreachable, credentials rejected, or the branch
///   absent on the remote).
pub fn ensure_comparable(root: &Path, branch: &str, fetch: &FetchDefault) -> Result<()> {
    let Some(repo) = origin_repo(root, branch) else {
        return Ok(());
    };
    let shallow = repo.is_shallow().context("read the shallow boundary")?;
    let missing = peel_remote(&repo, &format!("refs/remotes/origin/{branch}")).is_none();
    match (shallow, missing) {
        (true, _) => fetch_one_branch(&repo, branch, fetch, Shallow::undo()),
        (false, true) => fetch_one_branch(&repo, branch, fetch, Shallow::NoChange),
        (false, false) => Ok(()),
    }
}

/// Materialize the repository tree at release tag `tag` into `dir`, returning
/// the path inside `dir` that corresponds to `root`.
///
/// Looks up `refs/tags/<tag>` locally first. When absent and the repository
/// has an `origin` remote, fetches `refs/tags/<tag>` alone through `fetch`
/// (depth 1 on a shallow clone, `NoChange` on a full clone so full history is
/// preserved). Regular files keep their executable bit and symlinks are
/// skipped, matching [`crate::MergeBase::write_to`].
///
/// # Errors
///
/// Returns an error when `root` is outside a git repository, when `tag` is
/// empty or exists neither locally nor on `origin`, or when the tree cannot be
/// read or written.
pub fn extract_tag_tree(
    root: &Path,
    tag: &str,
    dir: &Path,
    fetch: &FetchDefault,
) -> Result<PathBuf> {
    #[cfg(unix)]
    use std::fs::Permissions;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    ensure!(!tag.is_empty(), "baseline tag name must not be empty");
    let repo =
        discover(root).context("extracting a baseline release tag needs a git repository")?;
    let mut commit_id = peel_tag_commit(&repo, tag)?;
    if commit_id.is_none() && has_origin(&repo) {
        let shallow = if repo.is_shallow().context("read the shallow boundary")? {
            Shallow::DepthAtRemote(NonZeroU32::MIN)
        } else {
            Shallow::NoChange
        };
        let spec = format!("+refs/tags/{tag}:refs/tags/{tag}");
        fetch_one_ref(&repo, &spec, fetch, shallow, "fetch the baseline tag")?;
        commit_id = peel_tag_commit(&repo, tag)?;
    }
    let Some(commit_id) = commit_id else {
        bail!(
            "baseline tag {tag} was not found locally or on origin; verctl semver needs the release tag to build locked rustdoc JSON"
        );
    };
    let tree = repo
        .find_commit(commit_id)
        .with_context(|| format!("read commit {commit_id} for tag {tag}"))?
        .tree()
        .with_context(|| format!("read tree for tag {tag}"))?;
    let files = files_of(&tree)?;
    for (rel, (oid, kind)) in files {
        let mode = match kind {
            EntryKind::Blob => 0o644,
            EntryKind::BlobExecutable => 0o755,
            EntryKind::Link | EntryKind::Tree | EntryKind::Commit => continue,
        };
        let path = dir.join(&rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        let blob = repo
            .find_blob(oid)
            .with_context(|| format!("read blob {rel} at tag {tag}"))?;
        fs::write(&path, &blob.data).with_context(|| format!("write {}", path.display()))?;
        #[cfg(unix)]
        fs::set_permissions(&path, Permissions::from_mode(mode))
            .with_context(|| format!("chmod {}", path.display()))?;
        #[cfg(not(unix))]
        let _ = mode;
    }
    let prefix = project_prefix(&repo, root);
    Ok(if prefix.as_os_str().is_empty() { dir.to_path_buf() } else { dir.join(prefix) })
}

fn peel_tag_commit(repo: &gix::Repository, tag: &str) -> Result<Option<ObjectId>> {
    let full = format!("refs/tags/{tag}");
    let Some(mut reference) = repo
        .try_find_reference(&full)
        .with_context(|| format!("look up {full}"))?
    else {
        return Ok(None);
    };
    let commit = reference
        .peel_to_commit()
        .with_context(|| format!("tag {tag} does not point to a commit"))?;
    Ok(Some(commit.id().detach()))
}

/// Fetches `branch` alone into `origin/<branch>`, through a remote that carries
/// only that refspec and no tags, so the configured `origin` refspecs cannot
/// widen the fetch. `shallow` controls what happens to a shallow clone's
/// boundary.
fn fetch_one_branch(
    repo: &gix::Repository,
    branch: &str,
    fetch: &FetchDefault,
    shallow: Shallow,
) -> Result<()> {
    let spec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    fetch_one_ref(repo, &spec, fetch, shallow, "fetch the default branch")
}

fn fetch_one_ref(
    repo: &gix::Repository,
    spec: &str,
    fetch: &FetchDefault,
    shallow: Shallow,
    context: &str,
) -> Result<()> {
    let url = match fetch {
        FetchDefault::Origin => origin_url_of(repo)?,
        FetchDefault::GitHub {
            repository,
            token: _,
        } => github_https_url(repository),
    };
    let remote = repo
        .remote_at(url.as_str())
        .with_context(|| context.to_owned())?
        .with_fetch_tags(Tags::None)
        .with_refspecs([spec], Direction::Fetch)
        .with_context(|| context.to_owned())?;
    let connection = remote
        .connect(Direction::Fetch)
        .with_context(|| format!("git fetch {spec}"))?;
    let interrupt = AtomicBool::new(false);
    match fetch {
        FetchDefault::Origin => connection
            .prepare_fetch(Discard, Options::default())
            .with_context(|| format!("git fetch {spec}"))?
            .with_shallow(shallow)
            .receive(Discard, &interrupt),
        FetchDefault::GitHub {
            token,
            repository: _,
        } => connection
            .with_credentials(github_credentials(token))
            .prepare_fetch(Discard, Options::default())
            .with_context(|| format!("git fetch {spec}"))?
            .with_shallow(shallow)
            .receive(Discard, &interrupt),
    }
    .with_context(|| format!("git fetch {spec}"))?;
    Ok(())
}

/// Answers every credential request with `x-access-token` and `token`, kept in
/// memory: the token never reaches a URL, a config file, or a helper program.
fn github_credentials(token: &str) -> impl FnMut(Action) -> gix::Result<Option<Outcome>> + '_ {
    move |action| match action {
        Action::Get(context) => Ok(Some(Outcome {
            credentials: Credentials::UsernamePassword {
                username: github_git_user().to_owned(),
                password: token.to_owned(),
                oauth_refresh_token: None,
            },
            next: context.into(),
        })),
        Action::Store(_) | Action::Erase(_) => Ok(None),
    }
}

pub(crate) fn prove_default_history(root: &Path, candidates: &[String]) -> Result<Option<String>> {
    let repo = repo_covering(root).with_context(|| {
        format!(
            "release cannot prove HEAD is on the default branch: no git repository covers {}",
            root.display()
        )
    })?;
    let head = repo
        .head_commit()
        .context("release cannot prove HEAD is on the default branch: HEAD has no commit")?
        .id()
        .detach();
    let upstream = default_upstream_commit(&repo, candidates)?.context(
        "release cannot prove HEAD is on the default branch: there is no `origin` remote; add it and fetch the default branch",
    )?;
    if head == upstream {
        return Ok(None);
    }
    if repo.is_ancestor(head, upstream).context(
        "release cannot prove HEAD is on the default branch (need a full fetch, not a shallow clone)",
    )? {
        return Ok(None);
    }
    ensure!(
        !repo.is_shallow().context("read the shallow boundary")?,
        "release cannot prove HEAD is on the default branch (need a full fetch, not a shallow clone)"
    );
    Ok(Some(format!(
        "HEAD {head} is not an ancestor of the default branch at {upstream}"
    )))
}
