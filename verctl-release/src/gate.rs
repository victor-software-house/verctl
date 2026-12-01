//! The release gate and its branch enforcement level.
//!
//! While the default branch has a version whose release is incomplete,
//! `check registry` fails every other pull request and merge group, so HEAD
//! never moves past an unreleased version ([`check`]).
//! It first waits for a release workflow run at the default branch's tip, so
//! a pull request checked during a normal release passes.
//! A pull request labelled [`REPAIR_LABEL`] whose diff touches only
//! release/CI plumbing passes the release gate so a broken release can be
//! repaired.
//! A pull request labelled [`BYPASS_LABEL`] bypasses the release gate alone,
//! for a release that can never complete.
//!
//! Only a pull request, `pull_request_target` or `merge_group` event blocks
//! ([`Event`]).
//! Anywhere else the gate reports the pending release and never fails.
//! `release` runs the `registry` proof without it: that run is the pending
//! release, or changes nothing.
//!
//! [`Enforcement`] names how far the branch's rules enforce the gate, for
//! `status`.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use verctl_core::config::Config;
use verctl_core::registry_token::NewCrates;
use verctl_core::{bump, lookup};
use verctl_git as git;
use verctl_github as github;
use verctl_registry::Check;

use crate::versions::{self, Skip};
use crate::{forge, pending, publish, publisher, release};

/// The label of a pull request that bypasses the release gate. It follows the
/// `tool: state` form of release-please's `autorelease: pending`.
pub const BYPASS_LABEL: &str = "verctl: bypass-gate";

/// The label of a release-plumbing repair pull request that passes the
/// release gate when it modifies no package manifests, lockfiles, changelogs,
/// source files, or fragments.
pub const REPAIR_LABEL: &str = "verctl: repair-release";

/// How long the wait for a running release sleeps between two reads of its
/// workflow runs.
const POLL: Duration = Duration::from_secs(30);

/// The Actions event of a run that the gate blocks: a pull request, or a
/// merge group, with what its payload contains about the label.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// A `pull_request` or `pull_request_target` event, and the labels its
    /// payload contains.
    PullRequest {
        /// The names of the labels on the pull request.
        labels: Vec<String>,
    },
    /// A `merge_group` event, and the pull request its head ref names, whose
    /// labels only the API serves.
    MergeGroup {
        /// The number in `gh-readonly-queue/<base>/pr-<n>-<sha>`, or `None`
        /// when the head ref has another shape.
        pull_request: Option<u64>,
    },
}

/// The part of an event payload the gate reads.
#[derive(Deserialize)]
struct Payload {
    pull_request: Option<PullRequestPayload>,
    merge_group: Option<MergeGroupPayload>,
}

#[derive(Deserialize)]
struct PullRequestPayload {
    #[serde(default)]
    labels: Vec<LabelPayload>,
}

#[derive(Deserialize)]
struct LabelPayload {
    name: String,
}

#[derive(Deserialize)]
struct MergeGroupPayload {
    head_ref: String,
}

impl Event {
    /// The event of this Actions run, or `None` for any other event, or
    /// outside Actions. It reads `GITHUB_EVENT_NAME` and, for a blocking
    /// event, the payload at `GITHUB_EVENT_PATH`.
    ///
    /// # Errors
    ///
    /// Returns an error when the event is a blocking one and its payload is
    /// unset, unreadable, not JSON, or lacks the object the event names.
    pub fn from_env() -> Result<Option<Self>> {
        let Ok(name) = env::var("GITHUB_EVENT_NAME") else {
            return Ok(None);
        };
        if !matches!(
            name.as_str(),
            "pull_request" | "pull_request_target" | "merge_group"
        ) {
            return Ok(None);
        }
        let path = env::var("GITHUB_EVENT_PATH")
            .with_context(|| format!("a {name} event needs GITHUB_EVENT_PATH"))?;
        let raw =
            fs::read_to_string(&path).with_context(|| format!("read GITHUB_EVENT_PATH {path}"))?;
        let payload: Payload = serde_json::from_str(&raw)
            .with_context(|| format!("parse GITHUB_EVENT_PATH {path}"))?;
        if name == "merge_group" {
            let group = payload
                .merge_group
                .context("the merge_group event has no merge_group")?;
            return Ok(Some(Self::MergeGroup {
                pull_request: queued_pull_request(&group.head_ref),
            }));
        }
        let pull = payload
            .pull_request
            .with_context(|| format!("the {name} event has no pull_request"))?;
        Ok(Some(Self::PullRequest {
            labels: pull.labels.into_iter().map(|label| label.name).collect(),
        }))
    }

    /// The labels on the pull request. A merge group reads the labels of its
    /// pull request through the API.
    ///
    /// # Errors
    ///
    /// Returns an error when the API cannot give a merge group's labels, as
    /// described for [`github::pull_labels`].
    fn labels(&self, token: &str, repo: &github::Repo) -> Result<Vec<String>> {
        match self {
            Self::PullRequest { labels } => Ok(labels.clone()),
            Self::MergeGroup {
                pull_request: Some(number),
            } => github::pull_labels(token, repo, *number),
            Self::MergeGroup { pull_request: None } => Ok(Vec::new()),
        }
    }
}

/// The pull request number in a merge group's head ref,
/// `refs/heads/gh-readonly-queue/<base>/pr-<n>-<sha>`.
fn queued_pull_request(head_ref: &str) -> Option<u64> {
    let (_, entry) = head_ref
        .strip_prefix("refs/heads/gh-readonly-queue/")?
        .rsplit_once('/')?;
    entry.strip_prefix("pr-")?.split('-').next()?.parse().ok()
}

/// A package whose release at the default branch's version is incomplete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PendingRelease {
    /// The package name.
    pub name: String,
    /// The version the default branch has, which HEAD has too.
    pub version: String,
}

/// What the release gate found.
///
/// Not `#[non_exhaustive]`: the binary builds one in its presentation tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Gate {
    /// No release of a version the default branch has is incomplete.
    Open,
    /// Blocking event (pull request or merge group): each pending release
    /// fails the check.
    Blocked {
        /// Each pending release, in package order.
        pending: Vec<PendingRelease>,
    },
    /// Non-blocking event: each pending release is reported as a notice.
    Advisory {
        /// Each pending release, in package order.
        pending: Vec<PendingRelease>,
    },
    /// The pull request carries [`REPAIR_LABEL`] and modifies only
    /// release/CI plumbing: each pending release is a notice naming the label.
    Repairing {
        /// Each pending release, in package order.
        pending: Vec<PendingRelease>,
    },
    /// The pull request carries [`BYPASS_LABEL`]: each pending release is a
    /// notice naming the label.
    Bypassed {
        /// Each pending release, in package order.
        pending: Vec<PendingRelease>,
    },
    /// The releases could not be searched: no token, or no answer from
    /// GitHub or a registry, on an event that never fails the gate.
    Unavailable {
        /// Why the gate could not run.
        reason: String,
    },
}

impl Gate {
    /// One message per pending release, when the gate blocks the check.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        match self {
            Self::Blocked { pending } => pending
                .iter()
                .map(|release| {
                    format!(
                        "`{name}@{version}` is not fully released on the default branch; finish or repair that release first, label a release-plumbing repair PR `{REPAIR_LABEL}`, or label this pull request `{BYPASS_LABEL}` for a release that can never complete",
                        name = release.name,
                        version = release.version,
                    )
                })
                .collect(),
            Self::Open
            | Self::Advisory { pending: _ }
            | Self::Repairing { pending: _ }
            | Self::Bypassed { pending: _ }
            | Self::Unavailable { reason: _ } => Vec::new(),
        }
    }

    /// One notice per pending release the gate only reports or bypassed, or
    /// the reason it did not run.
    #[must_use]
    pub fn notices(&self) -> Vec<String> {
        match self {
            Self::Advisory { pending } => pending
                .iter()
                .map(|release| {
                    format!(
                        "`{name}@{version}` is not fully released on the default branch; a pull request or merge group fails on it, and this run only reports it",
                        name = release.name,
                        version = release.version,
                    )
                })
                .collect(),
            Self::Repairing { pending } => pending
                .iter()
                .map(|release| {
                    format!(
                        "`{name}@{version}` is not fully released on the default branch; the label `{REPAIR_LABEL}` admits this release-plumbing repair pull request",
                        name = release.name,
                        version = release.version,
                    )
                })
                .collect(),
            Self::Bypassed { pending } => pending
                .iter()
                .map(|release| {
                    format!(
                        "`{name}@{version}` is not fully released on the default branch; the label `{BYPASS_LABEL}` bypasses the release gate",
                        name = release.name,
                        version = release.version,
                    )
                })
                .collect(),
            Self::Unavailable { reason } => {
                vec![format!("release gate not checked: {reason}")]
            }
            Self::Open | Self::Blocked { pending: _ } => Vec::new(),
        }
    }
}

/// What the gate reads besides the checkout.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Settings<'a> {
    /// The crates.io sparse index root, as [`pending::pending`] reads it.
    pub index: &'a str,
    /// How long to wait for a running release before deciding.
    pub wait: Duration,
}

impl<'a> Settings<'a> {
    /// Settings that read `index` and wait up to `wait`.
    #[must_use]
    pub const fn new(index: &'a str, wait: Duration) -> Self {
        Self { index, wait }
    }
}

/// The release gate of `config` at HEAD.
///
/// On a blocking [`Event`] it waits for a running release workflow run at the
/// default branch's tip, then searches for the pending releases and fails them
/// unless the pull request carries [`BYPASS_LABEL`]. Elsewhere it searches
/// without waiting, and reports.
///
/// The pending releases are the incomplete ones at HEAD
/// ([`pending::pending`]) whose version equals the one the merge-base with the
/// default branch has. A Version PR, or a merge group whose earlier entry is
/// the Version PR, therefore does not block itself on its own new versions.
///
/// A config with no packages has nothing to release and is open.
///
/// # Errors
///
/// Returns an error when `GITHUB_TOKEN` is unset on a blocking event, when the
/// event payload cannot be read, when the wait runs out (`wait_for_release`),
/// or when the search or the label read fails. On any other event a lookup
/// GitHub or a registry gave no answer to is a [`Gate::Unavailable`] instead.
pub fn check(
    config: &Config,
    config_path: &Path,
    root: &Path,
    settings: &Settings<'_>,
) -> Result<Gate> {
    check_for_registry(config, config_path, root, settings).map(|(gate, _)| gate)
}

/// [`check`], alongside the names of workspace crates that `pending` proved
/// were absent at their package's already-tagged release commit (empty unless
/// the gate is [`Gate::Open`]).
pub(crate) fn check_for_registry(
    config: &Config,
    config_path: &Path,
    root: &Path,
    settings: &Settings<'_>,
) -> Result<(Gate, BTreeSet<String>)> {
    if config.packages.is_empty() {
        return Ok((Gate::Open, BTreeSet::new()));
    }
    let event = Event::from_env()?;
    let Some(token) = release::env_token() else {
        ensure!(
            event.is_none(),
            "the release gate reads the default branch's releases and workflow runs, and needs GITHUB_TOKEN"
        );
        return Ok((
            Gate::Unavailable {
                reason: "no GITHUB_TOKEN or GH_TOKEN".to_owned(),
            },
            BTreeSet::new(),
        ));
    };
    let Some(event) = event else {
        return advisory(config, config_path, root, &token, settings);
    };
    let repo = forge::repo(root)?;
    let tip = git::default_tip(root, &git::release_branch_candidates())?;
    wait_for_release(&token, &repo, &config.release_workflow, &tip, settings.wait)?;
    let (pending, post_tag_members) =
        pending_default_releases(config, config_path, root, &token, settings.index)?;
    if pending.is_empty() {
        return Ok((Gate::Open, post_tag_members));
    }
    let labels = event.labels(&token, &repo)?;
    let gate = if labels.iter().any(|label| label == BYPASS_LABEL) {
        Gate::Bypassed { pending }
    } else if labels.iter().any(|label| label == REPAIR_LABEL) {
        let disallowed = repair_disallowed_paths(root, config)?;
        ensure!(
            disallowed.is_empty(),
            "label `{REPAIR_LABEL}` only applies to release-plumbing changes, not: {paths}; move those edits to another pull request, or label this pull request `{BYPASS_LABEL}` for a release that can never complete",
            paths = disallowed.join(", "),
        );
        Gate::Repairing { pending }
    } else {
        Gate::Blocked { pending }
    };
    Ok((gate, BTreeSet::new()))
}

/// Changed paths relative to the default-branch merge-base that a
/// [`REPAIR_LABEL`] pull request may not touch.
fn repair_disallowed_paths(root: &Path, config: &Config) -> Result<Vec<String>> {
    let Some(base) = git::MergeBase::read(root, &git::release_branch_candidates())? else {
        bail!(
            "label `{REPAIR_LABEL}` requires a merge-base with the default branch to verify only release-plumbing files changed"
        );
    };
    Ok(disallowed_repair_paths(base.changed(), config, root))
}

/// Filters `changed` to the paths a [`REPAIR_LABEL`] pull request is not
/// allowed to modify: fragments, package manifests, changelogs, lockfiles,
/// and anything outside release/CI plumbing.
fn disallowed_repair_paths<'a>(
    changed: impl IntoIterator<Item = &'a String>,
    config: &Config,
    root: &Path,
) -> Vec<String> {
    let package_paths: BTreeSet<String> = config
        .packages
        .iter()
        .flat_map(|spec| {
            let manifest = normalize_rel(&spec.path);
            let changelog_abs = spec.changelog_path(root);
            let changelog = changelog_abs
                .strip_prefix(root)
                .map_or_else(|_| normalize_rel(&changelog_abs), normalize_rel);
            [manifest, changelog]
        })
        .collect();
    changed
        .into_iter()
        .filter(|path| {
            let clean = path.trim_start_matches("./");
            package_paths.contains(clean)
                || is_package_artifact(clean)
                || !is_release_plumbing(clean)
        })
        .cloned()
        .collect()
}

fn normalize_rel(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches("./")
        .replace('\\', "/")
}

/// Whether `path` is a Changesets fragment or a standard package manifest or
/// lockfile that a release-repair pull request may never edit.
fn is_package_artifact(path: &str) -> bool {
    if path == ".changeset" || path.starts_with(".changeset/") {
        return true;
    }
    let file_name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    matches!(
        file_name,
        "Cargo.toml"
            | "Cargo.lock"
            | "package.json"
            | "bun.lock"
            | "bun.lockb"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "pyproject.toml"
            | "uv.lock"
            | "poetry.lock"
            | "pdm.lock"
            | "go.mod"
            | "go.sum"
            | "VERSION"
    )
}

/// Whether `path` belongs to release/CI plumbing that a [`REPAIR_LABEL`] pull
/// request may change to let an incomplete release finish.
fn is_release_plumbing(path: &str) -> bool {
    path.starts_with(".github/workflows/")
        || path.starts_with(".github/workflow-policy/")
        || path == ".github/actionlint.yaml"
        || path.starts_with(".ctl/")
        || path.starts_with(".config/mise/")
        || path.starts_with("mise-tasks/")
        || path.starts_with("tasks/")
        || path.starts_with("actions/")
        || path == ".copier-answers.yml"
        || path == ".miserc.toml"
        || is_root_mise_file(path)
}

fn is_root_mise_file(path: &str) -> bool {
    let ext = Path::new(path).extension();
    !path.contains('/')
        && path.starts_with("mise.")
        && ext.is_some_and(|e| e == "toml" || e == "lock")
}

/// The gate on an event that never fails it.
fn advisory(
    config: &Config,
    config_path: &Path,
    root: &Path,
    token: &str,
    settings: &Settings<'_>,
) -> Result<(Gate, BTreeSet<String>)> {
    match pending_default_releases(config, config_path, root, token, settings.index) {
        Ok((pending, post_tag_members)) if pending.is_empty() => Ok((Gate::Open, post_tag_members)),
        Ok((pending, _)) => Ok((Gate::Advisory { pending }, BTreeSet::new())),
        Err(error) if lookup::is_unavailable(&error) => Ok((
            Gate::Unavailable {
                reason: format!("{error:#}"),
            },
            BTreeSet::new(),
        )),
        Err(error) => Err(error),
    }
}

/// Wait while a run of the workflow file `workflow` at commit `tip` has not
/// ended, reading its runs every 30 seconds, or sooner when less of `limit`
/// is left. It returns once no such run is active.
///
/// # Errors
///
/// Returns an error naming the run's URL and the limit when a run is still
/// active at the limit, or when the runs cannot be listed, as described for
/// [`github::active_run`].
fn wait_for_release(
    token: &str,
    repo: &github::Repo,
    workflow: &str,
    tip: &str,
    limit: Duration,
) -> Result<()> {
    let started = Instant::now();
    loop {
        let Some(run) = github::active_run(token, repo, workflow, tip)? else {
            return Ok(());
        };
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            bail!(
                "the release run {url} was still running when the {seconds}-second limit of --release-wait (VERCTL_RELEASE_WAIT) ran out; rerun this check once it ends, or raise the limit",
                url = run.url,
                seconds = limit.as_secs(),
            );
        }
        thread::sleep(POLL.min(left));
    }
}

/// The incomplete releases at HEAD, kept when the version equals the one the
/// merge-base with the default branch has, the comparison `check versions`
/// makes.
fn pending_default_releases(
    config: &Config,
    config_path: &Path,
    root: &Path,
    token: &str,
    index: &str,
) -> Result<(Vec<PendingRelease>, BTreeSet<String>)> {
    let list = github::ReleaseList::default();
    let planned = pending::pending(
        config,
        config_path,
        root,
        token,
        pending::Assets::Include,
        &[],
        None,
        index,
        &NewCrates::Off,
        &list,
    )?;
    let mut post_tag_members = planned.post_tag_members;
    let candidates = git::release_branch_candidates();
    let baseline = versions::report_with(root, config, Skip::None, &candidates, &candidates)?;
    post_tag_members.extend(post_tag_members_on_default(
        config,
        root,
        token,
        &baseline.rows,
        &list,
    )?);
    let pending = planned
        .commits
        .into_iter()
        .flat_map(|commit| commit.packages)
        .filter(|package| {
            baseline.rows.iter().any(|row| {
                row.name == package.name
                    && row.released.as_deref() == Some(package.version.as_str())
            })
        })
        .map(|package| PendingRelease {
            name: package.name,
            version: package.version,
        })
        .collect();
    Ok((pending, post_tag_members))
}

/// Workspace crates added on the default branch after its current version tag,
/// for packages whose working-tree version moved ahead (such as a Version PR).
fn post_tag_members_on_default(
    config: &Config,
    root: &Path,
    token: &str,
    rows: &[versions::Row],
    list: &github::ReleaseList,
) -> Result<BTreeSet<String>> {
    let moved: Vec<(&versions::Row, &str)> = rows
        .iter()
        .filter_map(|row| {
            let prev = row.released.as_deref()?;
            (prev != row.local && !bump::unreleased(prev)).then_some((row, prev))
        })
        .collect();
    if moved.is_empty() {
        return Ok(BTreeSet::new());
    }
    let repo = forge::repo(root)?;
    let tip = git::default_tip(root, &git::release_branch_candidates())?;
    let planned = publish::plan(config, root)?;
    let mut added = BTreeSet::new();
    for (row, prev) in moved {
        let Some((spec, entry)) = config
            .packages
            .iter()
            .zip(&planned.packages)
            .find(|(spec, _)| spec.name == row.name)
        else {
            continue;
        };
        if entry.argv.is_empty() || publisher::workspace_members(config, spec, root)?.is_none() {
            continue;
        }
        let spec_manifest = root.join(&spec.path);
        let driver = spec.resolve(config, root)?;
        let Some(tip_raw) = git::file_at(root, &tip, &spec_manifest)? else {
            continue;
        };
        if pending::version_in(&driver, &tip_raw).as_deref() != Some(prev) {
            continue;
        }
        let tag = config
            .tags
            .render(prev, config.tags.uses_name().then_some(spec.name.as_str()))?;
        let release = github::release_state(token, &repo, &tag, list)?;
        let Some(named) = &release.tag else {
            continue;
        };
        if named.eq_ignore_ascii_case(&tip) {
            continue;
        }
        let Some(found) =
            git::tagged_commit_from(root, &tip, &spec_manifest, named, &|raw: &str| {
                pending::version_in(&driver, raw)
            })?
        else {
            continue;
        };
        let existed = pending::cargo_packages_at(root, &found.sha, &spec_manifest)?;
        for upload in publisher::uploads(config, spec, root, entry)? {
            if let Check::CratesIo { name } = upload.check
                && !existed.contains(&name)
            {
                added.insert(name);
            }
        }
    }
    Ok(added)
}

/// How far the default branch's rules enforce the release gate.
///
/// Not `#[non_exhaustive]`: the binary labels every enforcement level, so a
/// new one fails its build until it has a label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Enforcement {
    /// A `required_status_checks` rule and a merge queue apply: the job that
    /// runs `check registry` is required on the merge-group commit.
    MergeQueue,
    /// A `required_status_checks` rule applies and no merge queue does: the
    /// job is required on every pull request, up to date with the default
    /// branch.
    RulesetsWithoutQueue,
    /// No `required_status_checks` rule applies, so nothing makes `check
    /// registry` required: the operator runs `check versions registry` on the
    /// Version PR before merging, and the gate is reported, not enforced.
    Neither,
    /// The rules could not be read.
    Unknown {
        /// Why: no token, or the answer GitHub gave.
        reason: String,
    },
}

impl Enforcement {
    /// The enforcement level of the default branch's rules, from `GET
    /// /repos/{owner}/{repo}/rules/branches/{default}`.
    ///
    /// It never fails. Without a token, without a default branch name, or
    /// when GitHub refuses the read, as it does with a 403 or a 404 to a
    /// token that cannot read the rules, the level is
    /// [`Enforcement::Unknown`] with the reason.
    #[must_use]
    pub fn read(root: &Path) -> Self {
        let Some(token) = release::env_token() else {
            return Self::Unknown {
                reason: "no GITHUB_TOKEN or GH_TOKEN".to_owned(),
            };
        };
        Self::of_branch(root, &token).unwrap_or_else(|error| Self::Unknown {
            reason: format!("{error:#}"),
        })
    }

    fn of_branch(root: &Path, token: &str) -> Result<Self> {
        let branch = git::configured_default_branch()
            .or_else(github::event_default_branch)
            .or_else(|| git::upstream_default_branch(root))
            .context(
                "cannot tell the default branch: set VERCTL_DEFAULT_BRANCH, or run `git remote set-head origin --auto`",
            )?;
        let repo = forge::repo(root)?;
        Ok(Self::of_rules(&github::branch_rule_types(
            token, &repo, &branch,
        )?))
    }

    /// The enforcement level of a branch whose rules have these `types`.
    ///
    /// Only a `required_status_checks` rule can make the job that runs
    /// `check registry` required, so a branch without one is
    /// [`Enforcement::Neither`], whatever other rules it has. With that rule,
    /// a `merge_queue` rule makes the level [`Enforcement::MergeQueue`].
    fn of_rules(types: &[String]) -> Self {
        let has = |wanted: &str| types.iter().any(|kind| kind == wanted);
        match (has("required_status_checks"), has("merge_queue")) {
            (true, true) => Self::MergeQueue,
            (true, false) => Self::RulesetsWithoutQueue,
            (false, _) => Self::Neither,
        }
    }

    /// The enforcement level in a few words.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::MergeQueue => "merge queue".to_owned(),
            Self::RulesetsWithoutQueue => "rulesets without a queue".to_owned(),
            Self::Neither => "neither".to_owned(),
            Self::Unknown { reason } => format!("unknown ({reason})"),
        }
    }

    /// What the enforcement level leaves unenforced, or `None` when the gate
    /// is enforced or the level is not known.
    #[must_use]
    pub const fn gap(&self) -> Option<&'static str> {
        match self {
            Self::Neither => Some("reported, not enforced"),
            Self::MergeQueue | Self::RulesetsWithoutQueue | Self::Unknown { reason: _ } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use indoc::indoc;
    use verctl_core::config::Config;

    use super::{disallowed_repair_paths, is_release_plumbing};

    #[test]
    fn release_plumbing_paths_are_admitted_and_package_files_are_refused() {
        let config = Config::parse(indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "})
        .expect("config");
        let allowed = [
            ".github/workflows/release.yml",
            ".ctl/ver.yaml",
            ".ctl/templates/ver.jinja",
            ".config/mise/conf.d/rust.toml",
            "mise.toml",
            "mise.lock",
            "mise.release.toml",
            "mise.ci.lock",
            "mise-tasks/release.toml",
            "tasks/ver/ver",
            "actions/publish/action.yml",
            ".copier-answers.yml",
        ];
        for path in allowed {
            assert!(is_release_plumbing(path), "expected plumbing: {path}");
        }
        let changed: Vec<String> = allowed.iter().map(|path| (*path).to_owned()).collect();
        let disallowed = disallowed_repair_paths(&changed, &config, Path::new("."));
        assert_eq!(disallowed, Vec::<String>::new());

        let rejected = [
            "Cargo.toml",
            "Cargo.lock",
            "CHANGELOG.md",
            "src/lib.rs",
            ".changeset/fix.md",
            "verctl-core/src/lib.rs",
            "package.json",
            "VERSION",
        ];
        let rejected_changed: Vec<String> =
            rejected.iter().map(|path| (*path).to_owned()).collect();
        assert_eq!(
            disallowed_repair_paths(&rejected_changed, &config, Path::new(".")),
            rejected_changed
        );
    }
}
