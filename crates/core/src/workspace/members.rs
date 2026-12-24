//! Cargo workspace discovery and manifest metadata, read in-process.
//!
//! A package whose manifest is a virtual workspace publishes one member at a
//! time in dependency order. Reading `Cargo.toml` manifests, workspace globs,
//! and Cargo configuration directly via `cargo_toml`, `glob`, and
//! `cargo-config2` keeps `verctl status`, `verctl check`, and `verctl version`
//! independent of a `cargo` binary on `PATH`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
use toml_edit::DocumentMut;

mod manifest;

pub(crate) use manifest::is_excluded;
use manifest::read_workspace;

/// A workspace member that publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Member {
    /// The crate name.
    pub name: String,
    /// The version Cargo resolves for it.
    pub version: String,
    /// Its `Cargo.toml`.
    pub manifest: PathBuf,
    /// The registries its `publish` names. `None` when it names none, which
    /// lets it publish anywhere.
    pub publish: Option<Vec<String>>,
    /// Other published members of the same workspace that this member depends
    /// on through a publish-ordering dependency, sorted and without repeats.
    pub workspace_deps: Vec<String>,
}

/// Whether `manifest` is a virtual workspace manifest: a `[workspace]` table
/// and no `[package]` table.
///
/// # Errors
///
/// Returns an error when the manifest cannot be read or is not TOML.
pub fn is_virtual(manifest: &Path) -> Result<bool> {
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let document = raw
        .parse::<DocumentMut>()
        .with_context(|| manifest.display().to_string())?;
    Ok(document.contains_key("workspace") && !document.contains_key("package"))
}

/// Offline `cargo metadata --format-version 1 --no-deps --offline` view of a
/// Cargo workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspaceMetadata {
    /// Canonicalized workspace root directory.
    pub workspace_root: PathBuf,
    /// Resolved Cargo target directory.
    pub target_directory: PathBuf,
    /// Every workspace member package.
    pub packages: Vec<WorkspacePackage>,
}

/// One workspace member from offline `cargo metadata`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspacePackage {
    /// Package name.
    pub name: String,
    /// Package version.
    pub version: String,
    /// Path to the member's `Cargo.toml`.
    pub manifest_path: PathBuf,
    /// Declared and implicit features on this member.
    pub features: BTreeMap<String, Vec<String>>,
    /// Cargo targets declared or auto-discovered for this member.
    pub targets: Vec<WorkspaceTarget>,
}

/// One target of a [`WorkspacePackage`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspaceTarget {
    /// Target name.
    pub name: String,
    /// Cargo target kinds (`lib`, `rlib`, `proc-macro`, `bin`, and so on).
    pub kind: Vec<String>,
}

/// Load offline Cargo workspace metadata for `manifest` in-process without
/// spawning `cargo`.
///
/// # Errors
///
/// Returns an error when any manifest cannot be read or parsed, when a
/// non-glob workspace member is missing, or when Cargo configuration cannot be
/// loaded.
pub fn workspace_metadata(manifest: &Path) -> Result<WorkspaceMetadata> {
    let metadata = read_workspace(manifest)?;
    workspace_from_metadata(metadata)
}

/// Parse `cargo metadata --format-version 1 --no-deps` JSON into
/// [`WorkspaceMetadata`].
///
/// # Errors
///
/// Returns an error when `raw` is not valid `cargo metadata` JSON or omits
/// `workspace_root` or `target_directory`.
pub fn parse_workspace_metadata(raw: &str) -> Result<WorkspaceMetadata> {
    let metadata: Metadata = serde_json::from_str(raw).context("cargo metadata output")?;
    workspace_from_metadata(metadata)
}

fn workspace_from_metadata(metadata: Metadata) -> Result<WorkspaceMetadata> {
    ensure!(
        !metadata.workspace_root.as_os_str().is_empty(),
        "cargo metadata missing workspace_root"
    );
    ensure!(
        !metadata.target_directory.as_os_str().is_empty(),
        "cargo metadata missing target_directory"
    );
    let workspace_root = metadata
        .workspace_root
        .canonicalize()
        .unwrap_or(metadata.workspace_root);
    let packages = metadata
        .packages
        .into_iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .map(|package| WorkspacePackage {
            name: package.name,
            version: package.version,
            manifest_path: package.manifest_path,
            features: package.features,
            targets: package
                .targets
                .into_iter()
                .map(|target| WorkspaceTarget {
                    name: target.name,
                    kind: target.target_modes,
                })
                .collect(),
        })
        .collect();
    Ok(WorkspaceMetadata {
        workspace_root,
        target_directory: metadata.target_directory,
        packages,
    })
}

/// The members of the workspace at `manifest` that publish, each after the
/// published members it depends on.
///
/// A member with `publish = false` is omitted. Normal, build, and versioned
/// development dependencies order publishes; path-only development
/// dependencies do not. Independent members keep their workspace order.
///
/// # Errors
///
/// Returns an error when manifests cannot be read or parsed, or when
/// publish-ordering dependencies form a cycle ([cargo issue 4242]).
///
/// [cargo issue 4242]: https://github.com/rust-lang/cargo/issues/4242
pub fn members(manifest: &Path) -> Result<Vec<Member>> {
    let metadata = read_workspace(manifest)?;
    in_publish_order(&metadata)
}

/// Dependency and publish status of one Cargo workspace member.
#[derive(Debug, Clone)]
pub(crate) struct CargoNode {
    pub(crate) name: String,
    pub(crate) manifest_path: PathBuf,
    pub(crate) publishes: bool,
    pub(crate) counting_deps: Vec<String>,
}

/// Every member of the Cargo workspace containing `manifest`, with its
/// publish status and publish-ordering dependencies (normal, build,
/// target-specific, and versioned dev-dependencies).
pub(crate) fn cargo_nodes(manifest: &Path) -> Result<Vec<CargoNode>> {
    let metadata = read_workspace(manifest)?;
    let by_id: BTreeMap<&str, &Package> = metadata
        .packages
        .iter()
        .map(|package| (package.id.as_str(), package))
        .collect();
    Ok(metadata
        .workspace_members
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .map(|package| {
            let publishes = package
                .publish
                .as_ref()
                .is_none_or(|names| !names.is_empty());
            let counting_deps = package
                .dependencies
                .iter()
                .filter(|dependency| dependency.orders_publish())
                .map(|dependency| dependency.name.clone())
                .collect();
            CargoNode {
                name: package.name.clone(),
                manifest_path: package.manifest_path.clone(),
                publishes,
                counting_deps,
            }
        })
        .collect())
}

/// The version of every member of the workspace that contains `manifest`, by
/// crate name, published or not.
///
/// Resolves member globs and `version.workspace = true` in-process without
/// spawning `cargo`.
///
/// # Errors
///
/// Returns an error when any workspace manifest cannot be read or parsed.
pub fn versions(manifest: &Path) -> Result<BTreeMap<String, String>> {
    let metadata = read_workspace(manifest)?;
    Ok(metadata
        .packages
        .into_iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .map(|package| (package.name, package.version))
        .collect())
}

#[derive(Deserialize)]
pub(super) struct Metadata {
    pub(super) workspace_root: PathBuf,
    pub(super) target_directory: PathBuf,
    pub(super) packages: Vec<Package>,
    pub(super) workspace_members: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Package {
    pub(super) id: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) version: String,
    pub(super) manifest_path: PathBuf,
    #[serde(default)]
    pub(super) publish: Option<Vec<String>>,
    #[serde(default)]
    pub(super) dependencies: Vec<Dependency>,
    #[serde(default)]
    pub(super) features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub(super) targets: Vec<Target>,
}

#[derive(Deserialize)]
pub(super) struct Target {
    pub(super) name: String,
    #[serde(rename = "kind")]
    pub(super) target_modes: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Dependency {
    pub(super) name: String,
    pub(super) req: String,
    #[serde(rename = "kind")]
    pub(super) scope: Option<DependencyScope>,
}

/// Cargo's dependency scopes besides normal, which `cargo metadata` writes as
/// `null`.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum DependencyScope {
    Dev,
    Build,
}

impl Dependency {
    /// Whether `cargo publish` keeps this dependency, so its crate must be on
    /// the registry first. A path-only dependency has the requirement `*`.
    fn orders_publish(&self) -> bool {
        match self.scope {
            None | Some(DependencyScope::Build) => true,
            Some(DependencyScope::Dev) => self.req != "*",
        }
    }
}

/// Where a member stands in the depth-first walk that orders publishes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Visiting,
    Done,
}

fn in_publish_order(metadata: &Metadata) -> Result<Vec<Member>> {
    let by_id: BTreeMap<&str, &Package> = metadata
        .packages
        .iter()
        .map(|package| (package.id.as_str(), package))
        .collect();
    let published: Vec<&Package> = metadata
        .workspace_members
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .filter(|package| {
            package
                .publish
                .as_ref()
                .is_none_or(|names| !names.is_empty())
        })
        .collect();
    let index: BTreeMap<&str, usize> = published
        .iter()
        .enumerate()
        .map(|(at, package)| (package.name.as_str(), at))
        .collect();
    let edges: Vec<Vec<usize>> = published
        .iter()
        .map(|package| {
            package
                .dependencies
                .iter()
                .filter(|dependency| dependency.orders_publish())
                .filter_map(|dependency| index.get(dependency.name.as_str()).copied())
                .collect()
        })
        .collect();
    let mut marks = vec![None; published.len()];
    let mut path = Vec::new();
    let mut order = Vec::with_capacity(published.len());
    for start in 0..published.len() {
        visit(start, &edges, &mut marks, &mut path, &mut order).map_err(|cycle| {
            let names: Vec<&str> = cycle
                .iter()
                .filter_map(|&at| published.get(at).map(|package| package.name.as_str()))
                .collect();
            let chain = names.join(" -> ");
            anyhow!(
                "workspace members depend on each other in a cycle, which cargo cannot publish: {chain}; a path-only development dependency breaks it"
            )
        })?;
    }
    Ok(order
        .into_iter()
        .filter_map(|at| {
            let package = published.get(at)?;
            let workspace_deps: Vec<String> = edges
                .get(at)
                .into_iter()
                .flatten()
                .filter_map(|&dep| published.get(dep).map(|dep_pkg| dep_pkg.name.clone()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            Some(Member {
                name: package.name.clone(),
                version: package.version.clone(),
                manifest: package.manifest_path.clone(),
                publish: package.publish.clone(),
                workspace_deps,
            })
        })
        .collect())
}

/// Append `at` to `order` after everything it depends on. On a cycle, return
/// it as member indices, first and last the same.
fn visit(
    at: usize,
    edges: &[Vec<usize>],
    marks: &mut [Option<Mark>],
    path: &mut Vec<usize>,
    order: &mut Vec<usize>,
) -> Result<(), Vec<usize>> {
    match marks.get(at).copied().flatten() {
        Some(Mark::Done) => return Ok(()),
        Some(Mark::Visiting) => {
            let from = path.iter().position(|&on| on == at).unwrap_or_default();
            let mut cycle = path.get(from..).unwrap_or_default().to_vec();
            cycle.push(at);
            return Err(cycle);
        }
        None => {}
    }
    if let Some(mark) = marks.get_mut(at) {
        *mark = Some(Mark::Visiting);
    }
    path.push(at);
    if let Some(neighbors) = edges.get(at) {
        for &next in neighbors {
            visit(next, edges, marks, path, order)?;
        }
    }
    path.pop();
    if let Some(mark) = marks.get_mut(at) {
        *mark = Some(Mark::Done);
    }
    order.push(at);
    Ok(())
}

#[cfg(test)]
mod tests;
