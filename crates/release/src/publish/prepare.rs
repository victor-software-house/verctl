use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use ctl_core::formatdoc;
use verctl_core::config::{Config, PackageSpec};
use verctl_core::registry_token::NewCrates;
use verctl_core::{bump, graph};
use verctl_git::{self as git, FetchDefault};
use verctl_github as github;
use verctl_registry::CratesIo;

use super::assets::TagRelease;
use super::dry_run::{at_head, nothing_to_release, proof_failed};
use super::hooks::{HookPackage, build_packages};
use super::steps::ReleaseStepPlan;
use super::tags::zero_tags;
use super::{Allow, Check, Entry, Exemption, PendingRun, Plan, Row, Run, Scope};
use crate::publisher::Upload;
use crate::registry_check::{self, Proof};
use crate::{forge, pending, publisher, release};

/// What a run has found before its proofs and reads: the allowed proofs, the
/// GitHub token, the Releases list its lookups share, and the pending plan.
pub(super) struct Gate {
    pub(super) allowed: Vec<Exemption>,
    pub(super) token: String,
    pub(super) release_list: github::ReleaseList,
    pub(super) pending: pending::Plan,
}

/// Everything a run reads before its first write, once every proof passed.
pub(super) struct ReleaseContext<'a> {
    pub(super) token: String,
    pub(super) repo: github::Repo,
    pub(super) head: String,
    pub(super) uploads: Vec<(&'a Entry, Vec<Upload>)>,
    pub(super) already: Vec<Row>,
    pub(super) hook_packages: Vec<HookPackage>,
    pub(super) step_plan: Option<ReleaseStepPlan>,
    pub(super) tags: Vec<TagRelease>,
    pub(super) allowed: Vec<Exemption>,
    pub(super) shortfalls: Vec<pending::Shortfall>,
    pub(super) proof: Proof,
}

/// The end of a run's reads.
pub(super) enum Preparation<'a> {
    /// A run that ends here: nothing to release, or a dry run whose release
    /// proof failed.
    Stopped(Box<Run>),
    /// A run that goes on to its writes.
    Ready(Box<ReleaseContext<'a>>),
    /// A run with `--stage-missing` whose only proof failures are crates
    /// missing from crates.io: stage the mutable draft Release and its assets,
    /// publish any eligible existing crates.io prerequisites via OIDC, create
    /// no tag, and report [`Outcome::AwaitingBootstrap`].
    StageForBootstrap(Box<ReleaseContext<'a>>),
}

/// The reads a run makes after its pending plan and before its first write:
/// the release proof, the commit, the uploads and the Release of each tag.
/// A real run stops at a failed proof with an error, and a dry run returns
/// it as the report.
pub(super) fn read_release<'a>(
    inputs: &PendingRun<'a>,
    planned: &'a Plan,
    gate: Gate,
) -> Result<Preparation<'a>> {
    let PendingRun {
        config,
        config_path,
        root,
        mode,
        scope,
        allow: _,
        registry_token: _,
        crates_io,
    } = *inputs;
    let Gate {
        allowed,
        token,
        release_list,
        pending,
    } = gate;
    if pending.is_empty() {
        let mut run = nothing_to_release(allowed, pending.shortfalls);
        if !mode.is_dry_run()
            && let Ok(head) = git::head_sha(root)
            && let Some(step_plan) = ReleaseStepPlan::for_rerun(config, planned, &head)?
        {
            run.steps = step_plan.run_released(config, root)?;
        }
        return Ok(Preparation::Stopped(Box::new(run)));
    }
    let proof = release_proof(config, config_path, root, crates_io, &scope.new_crates)?;
    let failures = proof.failures();
    let stage_for_bootstrap =
        !failures.is_empty() && scope.stage_missing && proof.only_missing_crates();
    if !failures.is_empty() && !stage_for_bootstrap {
        let joined = failures.join("\n");
        ensure!(
            mode.is_dry_run(),
            "{}",
            formatdoc! {"
                the release proof failed, and nothing was published:
                {joined}"}
        );
        let run = proof_failed(planned, pending, allowed, &proof);
        return Ok(Preparation::Stopped(Box::new(run)));
    }
    let head = git::head_sha(root)?;
    let here = at_head(&pending, &head)?;
    let selected = selected_packages(config, planned, here);
    let hook_packages = build_packages(&selected);
    let (uploads, already) = gather_uploads(config, root, here, &selected, scope, &head)?;
    let repo = forge::repo(root)?;
    let workdir = git::workdir_covering(root);
    let roots = workdir.as_deref().map(|repo_root| (root, repo_root));
    let zero_plans = zero_tags(config, &selected_zero(&selected), roots)?;
    let tags = planned
        .tags
        .iter()
        .chain(&zero_plans)
        .filter(|tag| {
            tag.packages.iter().any(|named| {
                here.packages
                    .iter()
                    .any(|package| package.name == named.name)
            })
        })
        .map(|tag| TagRelease::read(config, root, &token, &repo, tag, &head, &release_list))
        .collect::<Result<Vec<_>>>()?;
    let step_plan = ReleaseStepPlan::create(config, &selected, &tags, &head)?;
    let context = Box::new(ReleaseContext {
        token,
        repo,
        head,
        uploads,
        already,
        hook_packages,
        step_plan,
        tags,
        allowed,
        shortfalls: pending.shortfalls,
        proof,
    });
    if stage_for_bootstrap {
        Ok(Preparation::StageForBootstrap(context))
    } else {
        Ok(Preparation::Ready(context))
    }
}

/// The packages of `config` that `here` has, with their plan entries.
fn selected_packages<'a>(
    config: &'a Config,
    planned: &'a Plan,
    here: &pending::Commit,
) -> Vec<(&'a PackageSpec, &'a Entry)> {
    planned
        .packages
        .iter()
        .filter(|entry| {
            here.packages
                .iter()
                .any(|package| package.name == entry.name)
        })
        .filter_map(|entry| config.find(&entry.name).ok().map(|spec| (spec, entry)))
        .collect()
}

/// The entries among `selected` at `0.0.0`, whose tags [`zero_tags`] renders.
fn selected_zero<'a>(selected: &[(&PackageSpec, &'a Entry)]) -> Vec<&'a Entry> {
    selected
        .iter()
        .map(|(_, entry)| *entry)
        .filter(|entry| bump::unreleased(&entry.version))
        .collect()
}

/// The release proof of `config`: each check `release_checks` names, against
/// the crates.io API in `crates_io`, with its owner's token for `trust`.
fn release_proof(
    config: &Config,
    config_path: &Path,
    root: &Path,
    crates_io: CratesIo<'_>,
    new_crates: &NewCrates,
) -> Result<Proof> {
    registry_check::prove_at(
        config,
        config_path,
        root,
        crates_io.api,
        &config.release_checks,
        crates_io.owner_token,
        new_crates,
    )
}

/// The uploads of each package at HEAD, and the lines of those already listed.
type Gathered<'a> = (Vec<(&'a Entry, Vec<Upload>)>, Vec<Row>);

/// The uploads of the packages at HEAD, and a line for each one the registry
/// already lists, which runs no upload again.
///
/// With `scope.releases_only`, a package that still needs an upload fails the
/// run before any publisher starts.
fn gather_uploads<'a>(
    config: &Config,
    root: &Path,
    here: &pending::Commit,
    selected: &[(&PackageSpec, &'a Entry)],
    scope: &Scope,
    head: &str,
) -> Result<Gathered<'a>> {
    let mut uploads = Vec::new();
    let mut already = Vec::new();
    let mut cargo_deps: Option<BTreeMap<PathBuf, Vec<String>>> = None;
    for (spec, entry) in selected {
        if !entry.argv.is_empty() && listed(here, &entry.name) {
            already.push(Row {
                note: Some("already".to_owned()),
                ..Row::from(*entry)
            });
            continue;
        }
        ensure!(
            !scope.releases_only || entry.argv.is_empty(),
            "{name} {version} is not on its registry, and --releases-only starts no publisher; run verctl release without it at {head}",
            name = entry.name,
            version = entry.version,
        );
        let mut runs = if entry.argv.is_empty() {
            Vec::new()
        } else {
            publisher::uploads(config, spec, root, entry)?
        };
        if config.packages.len() > 1
            && let [single] = runs.as_mut_slice()
            && single.workspace_deps.is_empty()
            && single.manifest.file_name() == Some(OsStr::new("Cargo.toml"))
            && single.manifest.is_file()
        {
            let deps_map = match &cargo_deps {
                Some(map) => map,
                None => cargo_deps.insert(graph::cargo_package_deps(config, root)?),
            };
            let canonical = single
                .manifest
                .canonicalize()
                .unwrap_or_else(|_| single.manifest.clone());
            if let Some(deps) = deps_map.get(&canonical) {
                single.workspace_deps.clone_from(deps);
            }
        }
        uploads.push((*entry, runs));
    }
    Ok((uploads, already))
}

/// Whether `pending` found the version of `name` already uploaded, so a run
/// that only has the Release or its assets left, such as a draft to publish,
/// runs no upload for it.
fn listed(here: &pending::Commit, name: &str) -> bool {
    here.packages
        .iter()
        .any(|package| package.name == name && package.listed)
}

/// Remove a shallow clone's boundary before any history walk.
/// Verctl owns the fetch, so a depth-1 checkout still finds its version
/// commit.
///
/// # Errors
///
/// Returns an error when [`git::ensure_full_history`] fails.
pub fn full_history(root: &Path) -> Result<()> {
    git::configured_default_branch().map_or_else(
        || Ok(()),
        |branch| git::ensure_full_history(root, &branch, &FetchDefault::from_env()),
    )
}

/// The changelog, ancestry, and workflow proofs, which need no token. Each
/// finding the operator allowed comes back; any other refuses the run.
pub(super) fn prove_version_commit(
    config: &Config,
    root: &Path,
    planned: &Plan,
    allow: Allow,
) -> Result<Vec<Exemption>> {
    release::require_changelog_versions(
        config,
        root,
        planned
            .packages
            .iter()
            .filter(|entry| !bump::unreleased(&entry.version))
            .map(|entry| (entry.name.as_str(), entry.version.as_str())),
    )?;
    if let Some(branch) = git::configured_default_branch() {
        git::ensure_origin_head(root, &branch, &FetchDefault::from_env())?;
    }
    let mut allowed = Vec::new();
    for (check, found, allows) in [
        (
            Check::OffDefaultBranch,
            git::off_default_history(root)?,
            allow.off_default_branch,
        ),
        (
            Check::WorkflowChange,
            git::workflows_differ(root)?,
            allow.workflow_change,
        ),
    ] {
        let Some(reason) = found else { continue };
        ensure!(
            allows,
            "release refuses this commit: {reason}; pass {flag} to release anyway",
            flag = check.flag(),
        );
        allowed.push(Exemption { check, reason });
    }
    Ok(allowed)
}
