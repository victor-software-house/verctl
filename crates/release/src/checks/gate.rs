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

use std::{
    collections::BTreeSet,
    env,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use bok::With;
use serde::Serialize;
use verctl_core::{bump, config::Config, env::EventPayload, lookup, registry_token::NewCrates};
use verctl_git as git;
use verctl_github::{self as github, ReleaseList};
use verctl_registry::Check;

use crate::{
    forge,
    pending::{self, Assets, pending},
    publish, publisher, release,
    versions::{self, Skip},
};

mod rules;

pub use rules::Enforcement;
use rules::repair_disallowed_paths;
#[cfg(test)]
use rules::{disallowed_repair_paths, is_release_plumbing};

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

/// The Actions event of a run that the gate blocks: a pull request or a
/// merge group, carrying its pull request number so labels are always read
/// live through the GitHub API rather than from stale webhook snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// A `pull_request` or `pull_request_target` event and its pull request
    /// number.
    PullRequest {
        /// The pull request number from `pull_request.number`.
        pull_request: u64,
    },
    /// A `merge_group` event, and the pull request its head ref names.
    MergeGroup {
        /// The number in `gh-readonly-queue/<base>/pr-<n>-<sha>`, or `None`
        /// when the head ref has another shape.
        pull_request: Option<u64>,
    },
}

impl Event {
    /// The event of this Actions run, or `None` for any other event, or
    /// outside Actions. It reads `GITHUB_EVENT_NAME` and, for a blocking
    /// event, the payload through [`EventPayload::from_env`].
    ///
    /// # Errors
    ///
    /// Returns an error when the event is a blocking one and its payload is
    /// unset, unreadable, not JSON, or lacks the object the event names.
    pub fn from_env() -> Result<Option<Self>> {
        let Some((name, is_merge_group)) = env::var("GITHUB_EVENT_NAME").ok().and_then(|name| {
            let is_merge_group = match name.as_str() {
                "merge_group" => true,
                "pull_request" | "pull_request_target" => false,
                _ => return None,
            };
            Some((name, is_merge_group))
        }) else {
            return Ok(None);
        };
        let payload = EventPayload::from_env()?
            .with_context(|| format!("a {name} event needs GITHUB_EVENT_PATH"))?;
        if is_merge_group {
            ensure!(
                payload.merge_group_head_ref().is_some(),
                "the merge_group event has no merge_group.head_ref"
            );
            Ok(Some(Self::MergeGroup {
                pull_request: payload.queued_pull_request(),
            }))
        } else {
            let pull_request = payload
                .pull_request_number()
                .with_context(|| format!("the {name} event has no pull_request.number"))?;
            Ok(Some(Self::PullRequest { pull_request }))
        }
    }

    /// The pull request number associated with this event, if any.
    #[must_use]
    pub const fn pull_request(&self) -> Option<u64> {
        match self {
            Self::PullRequest { pull_request } => Some(*pull_request),
            Self::MergeGroup { pull_request } => *pull_request,
        }
    }

    /// The current labels on the pull request, read live through the GitHub
    /// API for both pull request and merge group events.
    ///
    /// # Errors
    ///
    /// Returns an error when the API cannot give the pull request's labels, as
    /// described for [`github::pull_labels`].
    fn labels(&self, token: &str, repo: &github::Repo) -> Result<Vec<String>> {
        self.pull_request().map_or_else(
            || Ok(Vec::new()),
            |number| github::pull_labels(token, repo, number),
        )
    }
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
#[derive(Debug, Clone, Copy, With)]
#[bok(const)]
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
    match (Event::from_env()?, release::try_env_token()?) {
        (Some(_), None) => bail!(
            "the release gate reads the default branch's releases and workflow runs, and needs GITHUB_TOKEN"
        ),
        (None, None) => Ok((
            Gate::Unavailable {
                reason: "no GITHUB_TOKEN or GH_TOKEN".to_owned(),
            },
            BTreeSet::new(),
        )),
        (None, Some(token)) => advisory(config, config_path, root, &token, settings),
        (Some(event), Some(token)) => {
            let repo = forge::repo(root)?;
            let tip = git::default_tip(root, &git::release_branch_candidates())?;
            wait_for_release(&token, &repo, &config.release_workflow, &tip, settings.wait)?;
            let (pending, post_tag_members) =
                pending_default_releases(config, config_path, root, &token, settings.index)?;
            if pending.is_empty() {
                Ok((Gate::Open, post_tag_members))
            } else {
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
        }
    }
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
    let list = ReleaseList::default();
    let planned = pending()
        .config(config)
        .config_path(config_path)
        .root(root)
        .token(token)
        .assets(Assets::Include)
        .declared_assets(&[])
        .crates_io_index(index)
        .new_crates(&NewCrates::Off)
        .list(&list)
        .call()?;
    let mut post_tag_members = planned.post_tag_members;
    let candidates = git::release_branch_candidates();
    let baseline = versions::report_with(root, config, Skip::None, &candidates, &candidates)?;
    post_tag_members.extend(post_tag_members_on_default(
        config,
        config_path,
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

/// Crates added or switched to crates.io on the default branch after its
/// current version tag.
///
/// Runs when the working-tree version moved ahead (such as a Version PR) or
/// when the default branch sits on a tagged `0.0.0` release.
fn post_tag_members_on_default(
    config: &Config,
    config_path: &Path,
    root: &Path,
    token: &str,
    rows: &[versions::Row],
    list: &ReleaseList,
) -> Result<BTreeSet<String>> {
    let moved: Vec<(&versions::Row, &str)> = rows
        .iter()
        .filter_map(|row| {
            let prev = row.released.as_deref()?;
            (prev != row.local || bump::unreleased(prev)).then_some((row, prev))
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
        let Some(entry) = planned.packages.iter().find(|entry| entry.name == row.name) else {
            continue;
        };
        let Ok(spec) = config.find(&entry.name) else {
            continue;
        };
        if entry.argv.is_empty() {
            continue;
        }
        let uploads = publisher::uploads(config, spec, root, entry)?;
        if !uploads
            .iter()
            .any(|upload| matches!(upload.check, Check::CratesIo { name: _ }))
        {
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
        let existed = pending::published_cargo_packages_at(
            root,
            config_path,
            &found.sha,
            &spec.name,
            &spec_manifest,
        )?;
        for upload in uploads {
            if let Check::CratesIo { name } = upload.check
                && !existed.contains(&name)
            {
                added.insert(name);
            }
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests;
