use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use verctl_core::config::Config;
use verctl_git::{self as git, MergeBase};
use verctl_github as github;

use super::REPAIR_LABEL;
use crate::{forge, release};

/// Changed paths relative to the default-branch merge-base that a
/// [`REPAIR_LABEL`] pull request may not touch.
pub(super) fn repair_disallowed_paths(root: &Path, config: &Config) -> Result<Vec<String>> {
    let Some(base) = MergeBase::read(root, &git::release_branch_candidates())? else {
        bail!(
            "label `{REPAIR_LABEL}` requires a merge-base with the default branch to verify only release-plumbing files changed"
        );
    };
    Ok(disallowed_repair_paths(base.changed(), config, root))
}

/// Filters `changed` to the paths a [`REPAIR_LABEL`] pull request is not
/// allowed to modify: fragments, package manifests, changelogs, lockfiles,
/// and anything outside release/CI plumbing.
pub(super) fn disallowed_repair_paths<'a>(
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
pub(super) fn is_release_plumbing(path: &str) -> bool {
    path.starts_with(".github/workflows/")
        || path.starts_with(".github/workflow-policy/")
        || path == ".github/actionlint.yaml"
        || path == ".github/arbitre.yaml"
        || path.starts_with(".ctl/")
        || path.starts_with(".config/mise/")
        || path.starts_with(".config/templates/")
        || is_config_declarations_file(path)
        || path == ".config/packslip.toml"
        || path.starts_with("mise-tasks/")
        || path.starts_with("tasks/")
        || path.starts_with("actions/")
        || path == ".copier-answers.yml"
        || path == ".miserc.toml"
        || is_root_mise_file(path)
}

fn is_config_declarations_file(path: &str) -> bool {
    path.strip_prefix(".config/ver.")
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}

fn is_root_mise_file(path: &str) -> bool {
    let ext = Path::new(path).extension();
    !path.contains('/')
        && path.starts_with("mise.")
        && ext.is_some_and(|e| e == "toml" || e == "lock")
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
        let token = match release::try_env_token() {
            Ok(Some(token)) => token,
            Ok(None) => {
                return Self::Unknown {
                    reason: "no GITHUB_TOKEN or GH_TOKEN".to_owned(),
                };
            }
            Err(error) => {
                return Self::Unknown {
                    reason: format!("{error:#}"),
                };
            }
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
