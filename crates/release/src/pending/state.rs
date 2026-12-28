use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{Context, Result};
use serde::Serialize;
use verctl_core::config::{MacosSigning, StepTimeout};
use verctl_git::VersionCommit;
use verctl_github::{self as github, ReleaseState};

use super::{AssetJob, Commit, Package, Plan, Shortfall};
use crate::{assets::MatrixTarget, publish};

/// One package's state, before grouping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PackageState {
    pub(super) package: Package,
    pub(super) commit: VersionCommit,
    pub(super) complete: bool,
    pub(super) missing_assets: Vec<MatrixTarget>,
    /// The tag the missing assets upload to.
    pub(super) assets_tag: String,
    /// Set when the Release is published, immutable, and lacks declared
    /// assets: it is complete, and an asset job could not upload them.
    pub(super) shortfall: Option<Shortfall>,
    /// The file names of every asset the Release is checked for.
    pub(super) declared: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Registry {
    Listed,
    Missing,
}

/// The file names target `target` owns: its explicit `outputs` list when
/// present, else its single `asset`.
pub(super) fn target_outputs(
    target: &MatrixTarget,
    outputs: &BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    outputs
        .get(&target.id)
        .cloned()
        .unwrap_or_else(|| vec![target.asset.clone()])
}

/// One package's state at its release commit.
#[cfg(test)]
pub(super) fn state_of(
    entry: &publish::Entry,
    commit: VersionCommit,
    presence: Registry,
    release: &ReleaseState,
    declared: &[MatrixTarget],
    assets_tag: &str,
    bundle: Option<&str>,
) -> PackageState {
    let empty_outputs = BTreeMap::new();
    state_of_with()
        .entry(entry)
        .commit(commit)
        .presence(presence)
        .release(release)
        .declared(declared)
        .outputs(&empty_outputs)
        .assets_tag(assets_tag)
        .maybe_bundle(bundle)
        .call()
}

/// One package's state at its release commit, expanding multi-file `raw`
/// target `outputs`.
#[bok::builder]
pub(super) fn state_of_with(
    entry: &publish::Entry,
    commit: VersionCommit,
    presence: Registry,
    release: &ReleaseState,
    declared: &[MatrixTarget],
    outputs: &BTreeMap<String, Vec<String>>,
    assets_tag: &str,
    bundle: Option<&str>,
) -> PackageState {
    let listed = matches!(presence, Registry::Listed);
    let mut missing = Vec::new();
    let mut missing_names = Vec::new();
    let mut declared_names = Vec::new();
    for target in declared {
        let files = target_outputs(target, outputs);
        let target_missing: Vec<String> = files
            .iter()
            .filter(|name| !release.assets.contains(name))
            .cloned()
            .collect();
        if !target_missing.is_empty() {
            missing.push(target.clone());
            missing_names.extend(target_missing);
        }
        declared_names.extend(files);
    }
    let missing_bundle =
        bundle.filter(|name| !release.assets.iter().any(|existing| existing == name));
    let published = release.release && !release.draft;
    let lacks = !missing.is_empty() || missing_bundle.is_some();
    let (missing_assets, missing_bundle, shortfall) = if published && release.immutable && lacks {
        let shortfall = Shortfall {
            tag: assets_tag.to_owned(),
            assets: missing_names
                .into_iter()
                .chain(missing_bundle.map(str::to_owned))
                .collect(),
        };
        (Vec::new(), None, Some(shortfall))
    } else {
        (missing, missing_bundle, None)
    };
    declared_names.extend(bundle.map(str::to_owned));
    PackageState {
        package: Package {
            name: entry.name.clone(),
            version: entry.version.clone(),
            listed,
        },
        commit,
        complete: listed
            && release.tag.is_some()
            && published
            && missing_assets.is_empty()
            && missing_bundle.is_none(),
        missing_assets,
        assets_tag: assets_tag.to_owned(),
        shortfall,
        declared: declared_names,
    }
}

/// The incomplete packages at one commit, while grouping.
struct CommitBucket {
    packages: Vec<Package>,
    missing: Vec<(MatrixTarget, String)>,
    declared: Vec<String>,
}

/// Group incomplete packages by the commit that releases them. Assets belong
/// to the first package, so each asset job uploads to the tag of that
/// package's version. External targets stay in `declared` and release
/// completeness checks while being omitted from `pending.assets`.
#[cfg(test)]
pub(super) fn group(states: Vec<PackageState>) -> Plan {
    group_with(
        states,
        &BTreeSet::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
    )
}

pub(super) fn group_with(
    states: Vec<PackageState>,
    external: &BTreeSet<String>,
    macos_signing: &BTreeMap<String, MacosSigning>,
    job_timeout_minutes: &BTreeMap<String, u64>,
    outputs: &BTreeMap<String, Vec<String>>,
    root_prefix: Option<&str>,
) -> Plan {
    let mut by_commit: BTreeMap<String, CommitBucket> = BTreeMap::new();
    let mut shortfalls = Vec::new();
    for mut state in states {
        shortfalls.extend(state.shortfall.take());
        if state.complete {
            continue;
        }
        let slot = by_commit
            .entry(state.commit.sha)
            .or_insert_with(|| CommitBucket {
                packages: Vec::new(),
                missing: Vec::new(),
                declared: Vec::new(),
            });
        slot.packages.push(state.package);
        slot.declared.extend(state.declared);
        let tag = state.assets_tag;
        slot.missing.extend(
            state
                .missing_assets
                .into_iter()
                .map(|target| (target, tag.clone())),
        );
    }
    let mut pending = Plan {
        shortfalls,
        ..Plan::default()
    };
    let newline = '\n'.to_string();
    for (sha, at) in by_commit {
        pending.assets.extend(
            at.missing
                .into_iter()
                .filter(|(target, _)| !external.contains(&target.id))
                .map(|(target, tag)| {
                    let signing = macos_signing
                        .get(&target.id)
                        .copied()
                        .unwrap_or(MacosSigning::None);
                    let job_minutes = job_timeout_minutes
                        .get(&target.id)
                        .copied()
                        .unwrap_or_else(|| StepTimeout::DEFAULT.job_minutes());
                    let files = target_outputs(&target, outputs);
                    let asset_paths = files
                        .iter()
                        .map(|name| {
                            root_prefix
                                .map_or_else(|| name.clone(), |prefix| format!("{prefix}/{name}"))
                        })
                        .collect::<Vec<_>>()
                        .join(&newline);
                    AssetJob::builder()
                        .commit(sha.clone())
                        .id(target.id)
                        .labels(target.labels)
                        .tag(tag)
                        .asset(target.asset)
                        .assets(files)
                        .asset_paths(asset_paths)
                        .macos_signing(signing)
                        .triple(target.triple)
                        .job_timeout_minutes(job_minutes)
                        .build()
                }),
        );
        pending.commits.push(Commit {
            sha,
            packages: at.packages,
            declared: at.declared,
        });
    }
    pending
}

#[derive(Serialize)]
struct AssetMatrix<'a> {
    include: &'a [AssetJob],
}

/// Append `commits` (a JSON list of HEAD, or empty), `pending`, `assets` (a
/// job matrix of commit, target id, labels, staged asset paths, macOS signing
/// mode, and target triple), `declared`, and `commit` to the step output file
/// `path`.
/// `declared` is the comma-separated file names of the assets HEAD's Release
/// is expected to contain, the packslip bundle included, empty when there are
/// none or nothing is pending, so a leg declares the same set the plan
/// scheduled. `commit` is the commit those releases are made at, empty when
/// nothing is pending.
///
/// # Errors
///
/// Returns an error when the output cannot be encoded or written.
pub fn write_github_output(pending: &Plan, path: &Path) -> Result<()> {
    let commits: Vec<&str> = pending
        .commits
        .iter()
        .map(|commit| commit.sha.as_str())
        .collect();
    let commits = serde_json::to_string(&commits).context("encode commits")?;
    let assets = serde_json::to_string(&AssetMatrix {
        include: &pending.assets,
    })
    .context("encode asset matrix")?;
    let declared = pending
        .commits
        .iter()
        .flat_map(|commit| commit.declared.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(",");
    let commit = pending
        .commits
        .first()
        .map_or("", |commit| commit.sha.as_str());
    let body = ctl_core::formatdoc! {"
        commits={commits}
        pending={pending}
        assets={assets}
        declared={declared}
        commit={commit}
        ",
        pending = !pending.is_empty(),
    };
    github::write_output(path, &body)
}
