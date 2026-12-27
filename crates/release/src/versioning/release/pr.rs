use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ctl_core::text::StrExt;
use semver::Version;
use verctl_core::changelog::{Commit, PullRequest};
use verctl_core::config::{Changelog, Config, Proposal};
use verctl_core::env::{github_server_url, version_branch};
use verctl_core::fragment::{self, Fragment};
use verctl_git::{self as git, BranchChange, PushOutcome, pull_request_number};
use verctl_github::{self as github, AutoMergeMethod};

use super::{pr_body_with_promoted, promoted_packages_in_body};
use crate::forge;
use crate::prepare::PlanEntry;

/// Where each fragment came from: the pull request that merged it, or the
/// commit that added it.
/// Empty unless `origin` is a GitHub remote.
/// The links point to the repository the fragments were committed to, and a
/// checkout without that remote renders the same bare entries everywhere.
#[derive(Debug, Clone, Default)]
pub struct FragmentOrigin {
    pub(super) by_path: BTreeMap<PathBuf, Origin>,
}

#[derive(Debug, Clone)]
pub(super) enum Origin {
    PullRequest(PullRequest),
    Commit(Commit),
}

/// Resolve each committed fragment to the commit that added it, and that
/// commit to the pull request its subject names (`… (#N)`, GitHub's squash
/// subject).
/// With a token, the pull request author is credited when [`credits`] allows
/// it.
/// A failed lookup credits no one, so a maintainer is never named by
/// accident.
///
/// # Errors
///
/// Returns an error when the history walk that finds the commit adding a
/// fragment fails, as [`git::added_by`] describes. A missing GitHub `origin`
/// is not an error and yields empty origins.
pub fn origins(
    root: &Path,
    token: Option<&str>,
    changelog: &Changelog,
    fragments: &[Fragment],
) -> Result<FragmentOrigin> {
    origins_with(root, token, changelog, fragments, &[])
}

/// [`origins`] for the pending `fragments` and for the `recovered` ones an
/// earlier candidate consumed. A recovered fragment is gone from HEAD, so its
/// origin is found from the commit that last had it ([`git::added_by_from`]).
///
/// # Errors
///
/// Returns an error under the conditions of [`origins`], and when a recovered
/// fragment's commit is not in the repository.
pub fn origins_with(
    root: &Path,
    token: Option<&str>,
    changelog: &Changelog,
    fragments: &[Fragment],
    recovered: &[RecoveredFragment],
) -> Result<FragmentOrigin> {
    let Ok(repo) = git::origin_url(root).and_then(|url| github::parse_remote(&url)) else {
        return Ok(FragmentOrigin::default());
    };
    let server = github_server_url();
    let base = format!("{server}/{}/{}", repo.owner, repo.name);
    let mut authors: BTreeMap<u64, Option<String>> = BTreeMap::new();
    let mut by_path = BTreeMap::new();
    let pending = fragments.iter().map(|fragment| (fragment, None));
    let earlier = recovered.iter().map(|recovered| {
        (
            &recovered.fragment,
            Some((recovered.file.as_path(), recovered.parent.as_str())),
        )
    });
    for (fragment, source) in pending.chain(earlier) {
        let added = match source {
            None => git::added_by(root, &fragment.path)?,
            Some((file, start)) => git::added_by_from(root, file, start)?,
        };
        let Some(added) = added else {
            continue;
        };
        let origin = if let Some(number) = pull_request_number(&added.subject) {
            let credited = authors
                .entry(number)
                .or_insert_with(|| {
                    token
                        .and_then(|token| github::pull_author(token, &repo, number).ok())
                        .filter(|author| credits(changelog, author))
                        .map(|author| author.login)
                })
                .clone();
            Origin::PullRequest(PullRequest {
                number,
                url: format!("{base}/pull/{number}"),
                user_url: credited.as_ref().map(|login| format!("{server}/{login}")),
                external_author: credited.is_some(),
                user: credited,
            })
        } else {
            Origin::Commit(Commit {
                short: added.sha.get(..7).unwrap_or(&added.sha).to_owned(),
                url: format!("{base}/commit/{}", added.sha),
            })
        };
        by_path.insert(fragment.path.clone(), origin);
    }
    Ok(FragmentOrigin { by_path })
}

/// Like [`origins_with`], resolved offline from commit `start` instead of HEAD.
///
/// Each pending fragment's path under `path_root` is mapped onto `root` so a
/// replay running in a scratch tree resolves git history against the real
/// repository while keying the returned origins by the scratch paths.
///
/// # Errors
///
/// Returns an error when `start` or a recovered fragment's commit is not in
/// the repository, or when the history walk fails.
pub fn origins_from(
    root: &Path,
    start: &str,
    path_root: &Path,
    fragments: &[Fragment],
    recovered: &[RecoveredFragment],
) -> Result<FragmentOrigin> {
    let Ok(repo) = git::origin_url(root).and_then(|url| github::parse_remote(&url)) else {
        return Ok(FragmentOrigin::default());
    };
    let server = github_server_url();
    let base = format!("{server}/{}/{}", repo.owner, repo.name);
    let mut by_path = BTreeMap::new();
    for fragment in fragments {
        let git_file = fragment
            .path
            .strip_prefix(path_root)
            .map_or_else(|_| fragment.path.clone(), |rel| root.join(rel));
        let Some(added) = git::added_by_from(root, &git_file, start)? else {
            continue;
        };
        by_path.insert(fragment.path.clone(), origin_for_commit(&base, &added));
    }
    for item in recovered {
        let Some(added) = git::added_by_from(root, &item.file, &item.parent)? else {
            continue;
        };
        by_path.insert(item.fragment.path.clone(), origin_for_commit(&base, &added));
    }
    Ok(FragmentOrigin { by_path })
}

fn origin_for_commit(base: &str, added: &git::AddedBy) -> Origin {
    pull_request_number(&added.subject).map_or_else(
        || {
            Origin::Commit(Commit {
                short: added.sha.get(..7).unwrap_or(&added.sha).to_owned(),
                url: format!("{base}/commit/{}", added.sha),
            })
        },
        |number| {
            Origin::PullRequest(PullRequest {
                number,
                url: format!("{base}/pull/{number}"),
                user_url: None,
                external_author: false,
                user: None,
            })
        },
    )
}

/// A fragment an earlier candidate's Version PR consumed, read back from
/// history for one package's section.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecoveredFragment {
    /// The fragment, reduced to the one package whose section it feeds, so it
    /// adds nothing to another package's section.
    ///
    /// Its `path` is the file followed by `@` and the commit that had it,
    /// such as `.changeset/fix.md@1a2b3c4d5e6f`. A pending fragment may reuse
    /// the file name, and the origins of the two are looked up by path, so the
    /// commit keeps them apart.
    pub fragment: Fragment,
    /// The file, where the working tree had it.
    pub file: PathBuf,
    /// Full hex SHA of a commit that still contains the file.
    pub parent: String,
}

/// The fragments earlier candidates consumed, for each plan entry whose
/// section must list them, oldest first.
///
/// Two entries need them:
///
/// - A stable version after candidates. Its section covers every change the
///   candidates carried, beside the fragments pending now.
/// - An entry no pending fragment names: the first candidate under a new tag.
///   Its section covers what the earlier candidates carried.
///
/// Every other entry renders from the pending fragments alone. A file in
/// `dir` that is not a fragment, such as `README.md`, is skipped.
///
/// # Errors
///
/// Returns an error when the history walk fails, as
/// [`git::candidate_deletions`] describes, including a shallow clone that
/// ends before the last stable release. It returns one too when a recovered
/// file is not a valid fragment.
pub fn recovered_fragments(
    root: &Path,
    dir: &Path,
    plan: &[PlanEntry],
    pending: &[Fragment],
) -> Result<Vec<RecoveredFragment>> {
    recovered_fragments_at(root, None, root, dir, plan, pending)
}

/// Like [`recovered_fragments`], starting from commit `start` and mapping plan
/// manifest paths from `path_root` onto `root`.
///
/// # Errors
///
/// Returns an error under the conditions of [`recovered_fragments`], or when
/// `start` does not resolve to a commit in the repository.
pub fn recovered_fragments_from(
    root: &Path,
    start: &str,
    path_root: &Path,
    dir: &Path,
    plan: &[PlanEntry],
    pending: &[Fragment],
) -> Result<Vec<RecoveredFragment>> {
    recovered_fragments_at(root, Some(start), path_root, dir, plan, pending)
}

fn recovered_fragments_at(
    root: &Path,
    start: Option<&str>,
    path_root: &Path,
    dir: &Path,
    plan: &[PlanEntry],
    pending: &[Fragment],
) -> Result<Vec<RecoveredFragment>> {
    let mut recovered = Vec::new();
    for entry in plan {
        let named = pending.iter().any(|fragment| {
            !fragment.summary.is_blank()
                && fragment
                    .packages
                    .iter()
                    .any(|package| package.name == entry.name)
        });
        let after_candidates = prerelease(&entry.from) && !prerelease(&entry.to);
        if named && !after_candidates {
            continue;
        }
        let read = |raw: &str| {
            entry
                .driver
                .read(raw)
                .ok()
                .map(|version| version.trim().to_owned())
        };
        let manifest = entry
            .path
            .strip_prefix(path_root)
            .map_or_else(|_| entry.path.clone(), |rel| root.join(rel));
        let deleted = start
            .map_or_else(
                || git::candidate_deletions(root, &manifest, &read, dir),
                |sha| git::candidate_deletions_from(root, sha, &manifest, &read, dir),
            )
            .with_context(|| format!("package {}", entry.name))?;
        for file in deleted.into_iter().rev() {
            if !fragment::is_fragment_path(&file.path) {
                continue;
            }
            let mut fragment = fragment::parse_str(&file.text, file.path.clone())
                .with_context(|| format!("a fragment candidate {} consumed", file.parent))?;
            fragment
                .packages
                .retain(|package| package.name == entry.name);
            if fragment.packages.is_empty() {
                continue;
            }
            let short = file.parent.get(..12).unwrap_or(&file.parent);
            fragment.path = PathBuf::from(format!("{}@{short}", file.path.display()));
            recovered.push(RecoveredFragment {
                fragment,
                file: file.path,
                parent: file.parent,
            });
        }
    }
    Ok(recovered)
}

/// Whether `version` is semver with a prerelease.
fn prerelease(version: &str) -> bool {
    Version::parse(version).is_ok_and(|version| !version.pre.is_empty())
}

/// Release notes credit no maintainer: a byline needs a login outside
/// `changelog.internal_authors`, a person rather than a bot, and a pull request
/// from a fork. The fork test only narrows the list; it never credits a listed
/// login.
#[must_use]
pub fn credits(changelog: &Changelog, author: &github::PullAuthor) -> bool {
    author.kind == "User" && author.from_fork && !changelog.is_internal(&author.login)
}

/// What the Version PR is called and which branch it targets.
///
/// Resolved before `version` writes anything, so a run that cannot resolve its
/// base fails and leaves the tree as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionPr {
    /// `proposal.title`; unset or empty means [`Proposal::DEFAULT_TITLE`].
    pub title: String,
    /// `proposal.commit_message`; unset or empty means the title.
    pub message: String,
    /// The branch resolved by [`forge::base_branch`].
    pub base: String,
}

impl VersionPr {
    /// Take the title and message from `proposal` and resolve the base.
    ///
    /// # Errors
    ///
    /// Returns an error when no base branch can be resolved, as
    /// [`forge::base_branch`] describes.
    pub fn new(proposal: &Proposal, root: &Path) -> Result<Self> {
        Ok(Self {
            title: proposal.title().to_owned(),
            message: proposal.commit_message().to_owned(),
            base: forge::base_branch(root)?,
        })
    }
}

/// The Version PR `open_or_update_pr` opened or updated.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrAction {
    /// The PR number.
    pub number: u64,
    /// The PR's web URL.
    pub url: String,
}

/// Auto-merge decision computed before opening or updating a Version PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PrAutoMerge {
    /// Arm auto-merge using the resolved GitHub merge method.
    Enable(AutoMergeMethod),
    /// Do not arm auto-merge, and disarm it if an open Version PR has it on.
    DisableIfEnabled,
    /// Leave any existing auto-merge state untouched.
    Leave,
}

/// Auto-merge action plus an optional notice to surface in the bump report.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AutoMergePlan {
    /// Decision passed to [`open_or_update_pr_with_auto_merge`].
    pub action: PrAutoMerge,
    /// Optional operator notice, for example when auto-merge is skipped.
    pub notice: Option<String>,
}

impl AutoMergePlan {
    /// Leaves any existing auto-merge state untouched with no notice.
    #[must_use]
    pub const fn leave() -> Self {
        Self {
            action: PrAutoMerge::Leave,
            notice: None,
        }
    }

    /// Disarms auto-merge when an open Version PR has it enabled, with no
    /// notice.
    #[must_use]
    pub const fn disable_if_enabled() -> Self {
        Self {
            action: PrAutoMerge::DisableIfEnabled,
            notice: None,
        }
    }
}

/// Auto-merge transition applied to a Version PR.
///
/// Not `#[non_exhaustive]`: the binary renders every state, so a new one
/// fails compilation at the match instead of silently falling through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoMergeChange {
    /// Auto-merge state was left as it was.
    Unchanged,
    /// Auto-merge was armed on the Version PR.
    Enabled,
    /// Auto-merge was disarmed on an open Version PR that became
    /// non-prerelease.
    Disabled,
}

/// Result of opening or updating a Version PR with an auto-merge decision.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrOutcome {
    /// The opened or updated pull request.
    pub pr: PrAction,
    /// Whether auto-merge was enabled, disabled, or left unchanged.
    pub auto_merge: AutoMergeChange,
}

/// Whether `plan` is non-empty and every target version carries a semver
/// prerelease identifier.
#[must_use]
pub fn is_prerelease_only(plan: &[PlanEntry]) -> bool {
    !plan.is_empty() && plan.iter().all(|entry| prerelease(&entry.to))
}

/// Computes the auto-merge decision for `plan` on `base` before any write.
///
/// Non-prerelease and mixed plans return [`PrAutoMerge::DisableIfEnabled`]
/// without contacting GitHub. Prerelease-only plans require a token other
/// than `VERCTL_JOB_TOKEN`. When `base` has no `required_status_checks`
/// ruleset, returns [`PrAutoMerge::Leave`] with a notice instead of failing.
///
/// # Errors
///
/// Returns an error when a prerelease-only plan uses `VERCTL_JOB_TOKEN`, or
/// cannot resolve the repository or branch ruleset.
pub fn plan_prerelease_auto_merge(
    root: &Path,
    token: &str,
    base: &str,
    plan: &[PlanEntry],
) -> Result<AutoMergePlan> {
    if !is_prerelease_only(plan) {
        return Ok(AutoMergePlan {
            action: PrAutoMerge::DisableIfEnabled,
            notice: None,
        });
    }
    if env::var("VERCTL_JOB_TOKEN")
        .ok()
        .filter(|value| !value.is_empty())
        .as_deref()
        == Some(token)
    {
        bail!(
            "--auto-merge-prerelease requires a GitHub App token, not the Actions job token (GITHUB_TOKEN does not trigger pull request checks)"
        );
    }
    let repo = forge::repo(root)?;
    let rules = github::branch_rule_types(token, &repo, base)?;
    if !rules.iter().any(|rule| rule == "required_status_checks") {
        return Ok(AutoMergePlan {
            action: PrAutoMerge::Leave,
            notice: Some(format!(
                "skipped prerelease auto-merge: `{base}` has no required_status_checks ruleset"
            )),
        });
    }
    let method = if rules.iter().any(|rule| rule == "merge_queue") {
        AutoMergeMethod::MergeQueue
    } else {
        AutoMergeMethod::Squash
    };
    Ok(AutoMergePlan {
        action: PrAutoMerge::Enable(method),
        notice: None,
    })
}

/// Push the Version PR branch and open the PR, or update the open one. `None`
/// when nothing changed.
///
/// Eligible changes (regular files, deletions, and updates to existing
/// executables) author GitHub-Verified commits via
/// [`github::commit_on_branch`]. New executables, mode downgrades (`100755` to
/// `100644`), and symlinks push over pure-Rust Smart HTTP via
/// [`git::commit_branch_and_push`].
///
/// # Errors
///
/// Returns an error when:
///
/// - The GitHub repository cannot be resolved.
/// - The branch cannot be committed or pushed (see [`github::commit_on_branch`]
///   and [`git::commit_branch_and_push`]).
/// - Looking up, updating, or creating the pull request fails.
///
/// A failure after the push leaves the branch pushed.
pub fn open_or_update_pr(
    root: &Path,
    token: &str,
    pr: &VersionPr,
    paths: &[PathBuf],
    changelog: &str,
) -> Result<Option<PrAction>> {
    open_or_update_pr_with_promoted(root, token, pr, paths, changelog, &[])
}

/// Like [`open_or_update_pr`], recording `promoted` package names in the PR
/// body when the Version PR promotes prerelease packages with no pending
/// fragments.
///
/// # Errors
///
/// Returns an error under the conditions of [`open_or_update_pr`].
pub fn open_or_update_pr_with_promoted(
    root: &Path,
    token: &str,
    pr: &VersionPr,
    paths: &[PathBuf],
    changelog: &str,
    promoted: &[String],
) -> Result<Option<PrAction>> {
    let body = pr_body_with_promoted(changelog, promoted)?;
    open_or_update_pr_with_body(root, token, pr, paths, &body)
}

/// Like [`open_or_update_pr`], sending a pre-rendered declarative pull request
/// `body` (for example from [`super::structured_pr_body`]).
///
/// # Errors
///
/// Returns an error under the conditions of [`open_or_update_pr`].
pub fn open_or_update_pr_with_body(
    root: &Path,
    token: &str,
    pr: &VersionPr,
    paths: &[PathBuf],
    body: &str,
) -> Result<Option<PrAction>> {
    Ok(
        open_or_update_pr_with_auto_merge(root, token, pr, paths, body, PrAutoMerge::Leave)?
            .map(|outcome| outcome.pr),
    )
}

/// Like [`open_or_update_pr_with_body`], applying `auto_merge` to the opened
/// or updated pull request.
///
/// # Errors
///
/// Returns an error under the conditions of [`open_or_update_pr`], or when
/// enabling or disabling GitHub auto-merge fails.
pub fn open_or_update_pr_with_auto_merge(
    root: &Path,
    token: &str,
    pr: &VersionPr,
    paths: &[PathBuf],
    body: &str,
    auto_merge: PrAutoMerge,
) -> Result<Option<PrOutcome>> {
    let repo = forge::repo(root)?;
    let branch = version_branch(&pr.base);
    let Some(prepared) = git::prepare_branch_changes(root, paths)? else {
        return Ok(None);
    };
    if prepared.is_github_graphql_eligible() {
        let request = build_graphql_commit_request(branch.clone(), pr.message.clone(), prepared);
        github::commit_on_branch(token, &repo, &request)?;
    } else {
        match git::commit_branch_and_push()
            .root(root)
            .branch(&branch)
            .message(&pr.message)
            .token(token)
            .github(&repo)
            .paths(paths)
            .call()?
        {
            PushOutcome::Empty => return Ok(None),
            PushOutcome::Pushed => {}
        }
    }
    if let Some(existing) = github::open_pr(token, &repo, &branch)? {
        let url = github::update_pr(token, &repo, existing.number, &pr.title, body)?;
        let change = match auto_merge {
            PrAutoMerge::Enable(method) => {
                github::enable_auto_merge(token, &repo, existing.number, method)?;
                AutoMergeChange::Enabled
            }
            PrAutoMerge::DisableIfEnabled
                if existing.auto_merge_enabled
                    && github::disable_auto_merge(token, &repo, existing.number)? =>
            {
                AutoMergeChange::Disabled
            }
            PrAutoMerge::DisableIfEnabled | PrAutoMerge::Leave => AutoMergeChange::Unchanged,
        };
        return Ok(Some(PrOutcome {
            pr: PrAction {
                number: existing.number,
                url,
            },
            auto_merge: change,
        }));
    }
    let created = github::create_pr()
        .token(token)
        .repo(&repo)
        .title(&pr.title)
        .head(&branch)
        .base(&pr.base)
        .body(body)
        .call()?;
    let change = match auto_merge {
        PrAutoMerge::Enable(method) => {
            github::enable_auto_merge(token, &repo, created.number, method)?;
            AutoMergeChange::Enabled
        }
        PrAutoMerge::DisableIfEnabled | PrAutoMerge::Leave => AutoMergeChange::Unchanged,
    };
    Ok(Some(PrOutcome {
        pr: PrAction {
            number: created.number,
            url: created.url,
        },
        auto_merge: change,
    }))
}

/// Closes an open `verctl/release/<base>` pull request when no pending
/// fragments remain, posting a comment that names the release commit (`HEAD`).
///
/// Returns `Ok(None)` when no Version PR is open for `pr.base`.
///
/// # Errors
///
/// Returns an error when the repository remote, `HEAD` commit, pull-request
/// lookup, comment, or close request fails.
pub fn close_stale_pr(root: &Path, token: &str, pr: &VersionPr) -> Result<Option<PrAction>> {
    close_stale_pr_impl(root, token, pr, None)
}

/// Like [`close_stale_pr`], leaving an open promotion Version PR open while
/// any package it promotes is still on a prerelease version at `HEAD`.
///
/// # Errors
///
/// Returns an error under the conditions of [`close_stale_pr`].
pub fn close_stale_pr_for(
    root: &Path,
    token: &str,
    pr: &VersionPr,
    config: &Config,
) -> Result<Option<PrAction>> {
    close_stale_pr_impl(root, token, pr, Some(config))
}

fn close_stale_pr_impl(
    root: &Path,
    token: &str,
    pr: &VersionPr,
    config: Option<&Config>,
) -> Result<Option<PrAction>> {
    let repo = forge::repo(root)?;
    let branch = version_branch(&pr.base);
    let Some(existing) = github::existing_pr(token, &repo, &branch)? else {
        return Ok(None);
    };
    if !git::head_contains_commit(root, &existing.base_sha)? {
        return Ok(None);
    }
    if let (Some(config), Some(body)) = (config, existing.body.as_deref()) {
        let promoted = promoted_packages_in_body(body);
        if promoted.iter().any(|name| {
            config
                .find(name)
                .ok()
                .and_then(|spec| spec.current(config, root).ok())
                .is_some_and(|current| prerelease(&current.version))
        }) {
            return Ok(None);
        }
    }
    let head = git::head_sha(root)?;
    let comment = format!(
        "Closing this Version PR: no pending fragments remain on `{base}` at {head}.",
        base = pr.base,
    );
    let url = github::close_pr(token, &repo, existing.number, &comment)?;
    Ok(Some(PrAction {
        number: existing.number,
        url,
    }))
}

fn build_graphql_commit_request(
    branch: String,
    message: String,
    prepared: git::PreparedBranchCommit,
) -> github::BranchCommitRequest {
    let mut additions = Vec::new();
    let mut deletions = Vec::new();
    for change in prepared.changes {
        match change {
            BranchChange::AddOrUpdate {
                path,
                contents,
                mode: _,
                previous_mode: _,
            } => additions.push(github::FileAddition { path, contents }),
            BranchChange::Delete { path } => deletions.push(path),
        }
    }
    github::BranchCommitRequest {
        branch,
        base_sha: prepared.parent_sha,
        message,
        additions,
        deletions,
    }
}

#[cfg(test)]
mod tests;
