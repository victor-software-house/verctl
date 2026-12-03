//! Cargo workspace discovery and manifest metadata, read in-process.
//!
//! A package whose manifest is a virtual workspace publishes one member at a
//! time in dependency order. Reading `Cargo.toml` manifests, workspace globs,
//! and Cargo configuration directly via `cargo_toml`, `glob`, and
//! `cargo-config2` keeps `verctl status`, `verctl check`, and `verctl version`
//! independent of a `cargo` binary on `PATH`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use cargo_config2::Config as CargoConfig;
use cargo_toml::{Dependency as TomlDependency, Manifest, Package as TomlPackage, Publish};
use glob::Pattern;
use serde::Deserialize;
use toml_edit::{DocumentMut, Item};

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
                    kind: target.kind,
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

fn read_workspace(manifest: &Path) -> Result<Metadata> {
    let canonical_manifest = manifest
        .canonicalize()
        .with_context(|| format!("resolve {}", manifest.display()))?;
    let entry_dir = canonical_manifest
        .parent()
        .with_context(|| format!("manifest {} has no parent", canonical_manifest.display()))?
        .to_path_buf();
    let entry_manifest = load_raw_manifest(&canonical_manifest)?;

    let (workspace_root, root_manifest) =
        find_workspace_root(&entry_dir, &canonical_manifest, entry_manifest)?;
    let target_directory = target_directory_of(&workspace_root)?;

    let (packages, workspace_members) = if let Some(ws_manifest) = root_manifest {
        let (packages, workspace_members) = load_workspace_members(&workspace_root, &ws_manifest)?;
        if entry_dir != workspace_root {
            ensure!(
                packages
                    .iter()
                    .any(|pkg| pkg.manifest_path == canonical_manifest),
                "current package {} believes it is in workspace {}, which does not include it",
                canonical_manifest.display(),
                workspace_root.join("Cargo.toml").display()
            );
        }
        (packages, workspace_members)
    } else {
        let pkg = load_package(&canonical_manifest, None)?;
        let id = pkg.id.clone();
        (vec![pkg], vec![id])
    };

    Ok(Metadata {
        workspace_root,
        target_directory,
        packages,
        workspace_members,
    })
}

fn load_raw_manifest(path: &Path) -> Result<Manifest> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    Manifest::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))
}

fn find_workspace_root(
    entry_dir: &Path,
    entry_manifest_path: &Path,
    entry_manifest: Manifest,
) -> Result<(PathBuf, Option<Manifest>)> {
    if entry_manifest.workspace.is_some() {
        return Ok((entry_dir.to_path_buf(), Some(entry_manifest)));
    }
    if let Some(ws_rel) = entry_manifest
        .package
        .as_ref()
        .and_then(|pkg| pkg.workspace.as_deref())
    {
        let ws_dir = entry_dir
            .join(ws_rel)
            .canonicalize()
            .with_context(|| format!("resolve package.workspace {}", ws_rel.display()))?;
        let ws_manifest = load_raw_manifest(&ws_dir.join("Cargo.toml"))?;
        ensure!(
            ws_manifest.workspace.is_some(),
            "{} declared package.workspace = {}, but {} has no [workspace]",
            entry_manifest_path.display(),
            ws_rel.display(),
            ws_dir.join("Cargo.toml").display()
        );
        return Ok((ws_dir, Some(ws_manifest)));
    }
    for ancestor in entry_dir.ancestors().skip(1) {
        let candidate_path = ancestor.join("Cargo.toml");
        if !candidate_path.is_file() {
            continue;
        }
        let candidate = load_raw_manifest(&candidate_path)?;
        if let Some(ws) = &candidate.workspace {
            if is_excluded(ancestor, &ws.exclude, entry_dir) {
                return Ok((entry_dir.to_path_buf(), None));
            }
            return Ok((ancestor.to_path_buf(), Some(candidate)));
        }
    }
    Ok((entry_dir.to_path_buf(), None))
}

fn load_workspace_members(
    ws_root: &Path,
    ws_manifest: &Manifest,
) -> Result<(Vec<Package>, Vec<String>)> {
    let ws = ws_manifest
        .workspace
        .as_ref()
        .context("expected [workspace] table")?;
    let mut member_dirs = Vec::new();
    let mut seen = BTreeSet::new();

    if ws_manifest.package.is_some() {
        let canonical = ws_root
            .canonicalize()
            .unwrap_or_else(|_| ws_root.to_path_buf());
        if seen.insert(canonical.clone()) {
            member_dirs.push(canonical);
        }
    }

    for pattern in &ws.members {
        let trimmed = pattern.trim_end_matches('/');
        if trimmed.contains(['*', '?', '[']) {
            let root_str = ws_root
                .to_str()
                .with_context(|| format!("non-UTF-8 workspace root {}", ws_root.display()))?;
            let pattern_str = format!("{}/{trimmed}", Pattern::escape(root_str));
            let mut matched = Vec::new();
            for entry in
                glob::glob(&pattern_str).with_context(|| format!("glob {pattern_str:?}"))?
            {
                let path = entry.with_context(|| format!("expand glob {pattern_str:?}"))?;
                if path.join("Cargo.toml").is_file() {
                    let canonical = path.canonicalize().unwrap_or(path);
                    matched.push(canonical);
                }
            }
            matched.sort();
            for dir in matched {
                if !is_excluded(ws_root, &ws.exclude, &dir) && seen.insert(dir.clone()) {
                    member_dirs.push(dir);
                }
            }
        } else {
            let dir = ws_root.join(trimmed);
            let manifest_path = dir.join("Cargo.toml");
            ensure!(
                manifest_path.is_file(),
                "workspace member {trimmed:?} has no Cargo.toml at {}",
                manifest_path.display()
            );
            let canonical = dir.canonicalize().unwrap_or(dir);
            if seen.insert(canonical.clone()) {
                member_dirs.push(canonical);
            }
        }
    }

    let mut packages = Vec::new();
    let mut workspace_members = Vec::new();
    let mut queue: VecDeque<PathBuf> = member_dirs.into_iter().collect();

    while let Some(dir) = queue.pop_front() {
        let manifest_path = dir.join("Cargo.toml");
        let workspace_ctx = if dir == ws_root {
            None
        } else {
            Some((ws_manifest, ws_root))
        };
        let (pkg, path_deps) = load_package_with_paths(&manifest_path, workspace_ctx)?;
        workspace_members.push(pkg.id.clone());
        packages.push(pkg);

        for dep_path in path_deps {
            let Ok(canonical) = dep_path.canonicalize() else {
                continue;
            };
            if !canonical.starts_with(ws_root)
                || is_excluded(ws_root, &ws.exclude, &canonical)
                || seen.contains(&canonical)
            {
                continue;
            }
            let dep_manifest_path = canonical.join("Cargo.toml");
            if !dep_manifest_path.is_file() {
                continue;
            }
            let dep_manifest = load_raw_manifest(&dep_manifest_path)?;
            if dep_manifest.workspace.is_some() {
                continue;
            }
            if seen.insert(canonical.clone()) {
                queue.push_back(canonical);
            }
        }
    }

    Ok((packages, workspace_members))
}

fn is_excluded(ws_root: &Path, exclude: &[String], candidate_dir: &Path) -> bool {
    let Ok(rel) = candidate_dir.strip_prefix(ws_root) else {
        return false;
    };
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    exclude.iter().any(|raw| {
        let pat = raw.trim_end_matches('/');
        if rel == Path::new(pat) || rel.starts_with(Path::new(pat)) {
            return true;
        }
        Pattern::new(pat).is_ok_and(|compiled| compiled.matches(&rel_str))
    })
}

fn load_package(manifest_path: &Path, workspace: Option<(&Manifest, &Path)>) -> Result<Package> {
    let (pkg, _) = load_package_with_paths(manifest_path, workspace)?;
    Ok(pkg)
}

fn load_package_with_paths(
    manifest_path: &Path,
    workspace: Option<(&Manifest, &Path)>,
) -> Result<(Package, Vec<PathBuf>)> {
    let raw = fs::read_to_string(manifest_path)
        .with_context(|| format!("read {}", manifest_path.display()))?;
    let mut manifest = Manifest::from_slice(raw.as_bytes())
        .with_context(|| format!("parse {}", manifest_path.display()))?;
    manifest
        .complete_from_path_and_workspace(manifest_path, workspace)
        .with_context(|| format!("complete manifest {}", manifest_path.display()))?;
    let Some(package) = manifest.package.as_ref() else {
        bail!("{} has no [package] table", manifest_path.display());
    };
    let version = package
        .version
        .get()
        .with_context(|| format!("resolve version in {}", manifest_path.display()))?
        .to_string();
    let publish = resolve_publish(&raw, package, &version, manifest_path)?;
    let member_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let mut dependencies = Vec::new();
    let mut path_deps = Vec::new();
    collect_deps(
        &manifest.dependencies,
        None,
        member_dir,
        &mut dependencies,
        &mut path_deps,
    );
    collect_deps(
        &manifest.build_dependencies,
        Some(DependencyKind::Build),
        member_dir,
        &mut dependencies,
        &mut path_deps,
    );
    collect_deps(
        &manifest.dev_dependencies,
        Some(DependencyKind::Dev),
        member_dir,
        &mut dependencies,
        &mut path_deps,
    );
    for target in manifest.target.values() {
        collect_deps(
            &target.dependencies,
            None,
            member_dir,
            &mut dependencies,
            &mut path_deps,
        );
        collect_deps(
            &target.build_dependencies,
            Some(DependencyKind::Build),
            member_dir,
            &mut dependencies,
            &mut path_deps,
        );
        collect_deps(
            &target.dev_dependencies,
            Some(DependencyKind::Dev),
            member_dir,
            &mut dependencies,
            &mut path_deps,
        );
    }

    let features = effective_features(&manifest);
    let targets = extract_targets(&manifest, &package.name);
    let id = format!("{}#{}", manifest_path.display(), package.name);

    Ok((
        Package {
            id,
            name: package.name.clone(),
            version,
            manifest_path: manifest_path.to_path_buf(),
            publish,
            dependencies,
            features,
            targets,
        },
        path_deps,
    ))
}

fn resolve_publish(
    raw: &str,
    package: &TomlPackage,
    version: &str,
    manifest_path: &Path,
) -> Result<Option<Vec<String>>> {
    let resolved = package
        .publish
        .get()
        .with_context(|| format!("resolve publish in {}", manifest_path.display()))?;
    match resolved {
        Publish::Flag(true) => Ok(None),
        Publish::Registry(registries) => Ok(Some(registries.clone())),
        Publish::Flag(false) => {
            if version == "0.0.0" && explicit_version_without_publish_key(raw) {
                Ok(None)
            } else {
                Ok(Some(Vec::new()))
            }
        }
    }
}

fn explicit_version_without_publish_key(raw: &str) -> bool {
    let Ok(doc) = raw.parse::<DocumentMut>() else {
        return false;
    };
    let Some(pkg) = doc.get("package").and_then(Item::as_table_like) else {
        return false;
    };
    pkg.contains_key("version") && !pkg.contains_key("publish")
}

fn collect_deps(
    table: &BTreeMap<String, TomlDependency>,
    kind: Option<DependencyKind>,
    member_dir: &Path,
    out: &mut Vec<Dependency>,
    path_deps: &mut Vec<PathBuf>,
) {
    for (key, dep) in table {
        let name = dep.package().unwrap_or(key).to_owned();
        let req = match dep {
            TomlDependency::Simple(req) => req.to_string(),
            TomlDependency::Detailed(detail) => {
                if let Some(rel) = detail.path.as_deref() {
                    path_deps.push(member_dir.join(rel));
                }
                detail
                    .version
                    .as_ref()
                    .map_or_else(|| "*".to_owned(), ToString::to_string)
            }
            TomlDependency::Inherited(_) => "*".to_owned(),
        };
        out.push(Dependency { name, req, kind });
    }
}

fn effective_features(manifest: &Manifest) -> BTreeMap<String, Vec<String>> {
    let mut features = manifest.features.clone();
    let explicit_dep_refs: BTreeSet<&str> = manifest
        .features
        .values()
        .flatten()
        .filter_map(|entry| entry.strip_prefix("dep:"))
        .collect();
    let all_deps = manifest
        .dependencies
        .iter()
        .chain(manifest.build_dependencies.iter())
        .chain(manifest.target.values().flat_map(|target| {
            target
                .dependencies
                .iter()
                .chain(target.build_dependencies.iter())
        }));
    for (key, dep) in all_deps {
        if dep.optional()
            && !explicit_dep_refs.contains(key.as_str())
            && !features.contains_key(key)
        {
            features.insert(key.clone(), vec![format!("dep:{key}")]);
        }
    }
    features
}

fn extract_targets(manifest: &Manifest, package_name: &str) -> Vec<Target> {
    let mut targets = Vec::new();
    if let Some(lib) = &manifest.lib {
        let name = lib
            .name
            .clone()
            .unwrap_or_else(|| package_name.replace('-', "_"));
        let kind = if lib.proc_macro {
            vec!["proc-macro".to_owned()]
        } else if !lib.crate_type.is_empty() {
            lib.crate_type.clone()
        } else {
            vec!["lib".to_owned()]
        };
        targets.push(Target { name, kind });
    }
    for bin in &manifest.bin {
        let name = bin.name.clone().unwrap_or_else(|| package_name.to_owned());
        targets.push(Target {
            name,
            kind: vec!["bin".to_owned()],
        });
    }
    targets
}

fn target_directory_of(workspace_root: &Path) -> Result<PathBuf> {
    let cfg = CargoConfig::load_with_cwd(workspace_root)
        .with_context(|| format!("load Cargo config from {}", workspace_root.display()))?;
    let dir = cfg
        .build
        .target_dir
        .unwrap_or_else(|| workspace_root.join("target"));
    Ok(if dir.is_absolute() {
        dir
    } else {
        workspace_root.join(dir)
    })
}

/// The parts of `cargo metadata --format-version 1` this module reads.
#[derive(Deserialize)]
struct Metadata {
    workspace_root: PathBuf,
    target_directory: PathBuf,
    packages: Vec<Package>,
    workspace_members: Vec<String>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    #[serde(default)]
    version: String,
    manifest_path: PathBuf,
    #[serde(default)]
    publish: Option<Vec<String>>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    req: String,
    kind: Option<DependencyKind>,
}

/// Cargo's dependency kinds besides normal, which `cargo metadata` writes as
/// `null`.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum DependencyKind {
    Dev,
    Build,
}

impl Dependency {
    /// Whether `cargo publish` keeps this dependency, so its crate must be on
    /// the registry first. A path-only dependency has the requirement `*`.
    fn orders_publish(&self) -> bool {
        match self.kind {
            None | Some(DependencyKind::Build) => true,
            Some(DependencyKind::Dev) => self.req != "*",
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
                .map(|&at| published[at].name.as_str())
                .collect();
            anyhow::anyhow!(
                "workspace members depend on each other in a cycle, which cargo cannot publish: {}; a path-only development dependency breaks it",
                names.join(" -> ")
            )
        })?;
    }
    Ok(order
        .into_iter()
        .map(|at| {
            let package = published[at];
            let workspace_deps: Vec<String> = edges[at]
                .iter()
                .map(|&dep| published[dep].name.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            Member {
                name: package.name.clone(),
                version: package.version.clone(),
                manifest: package.manifest_path.clone(),
                publish: package.publish.clone(),
                workspace_deps,
            }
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
    match marks[at] {
        Some(Mark::Done) => return Ok(()),
        Some(Mark::Visiting) => {
            let from = path.iter().position(|&on| on == at).unwrap_or_default();
            let mut cycle = path[from..].to_vec();
            cycle.push(at);
            return Err(cycle);
        }
        None => {}
    }
    marks[at] = Some(Mark::Visiting);
    path.push(at);
    for &next in &edges[at] {
        visit(next, edges, marks, path, order)?;
    }
    path.pop();
    marks[at] = Some(Mark::Done);
    order.push(at);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use indoc::indoc;
    use tempfile::TempDir;

    use super::{Metadata, in_publish_order, is_virtual, members};

    fn names(json: &str) -> Vec<String> {
        let metadata: Metadata = serde_json::from_str(json).unwrap();
        in_publish_order(&metadata)
            .unwrap()
            .into_iter()
            .map(|member| member.name)
            .collect()
    }

    #[test]
    fn a_dependent_listed_first_publishes_after_its_dependency() {
        let found = names(indoc! {r#"
            {
              "workspace_root": "/w",
              "target_directory": "/w/target",
              "workspace_members": ["app", "core"],
              "packages": [
                {"id": "app", "name": "app", "version": "0.0.2", "manifest_path": "/w/app/Cargo.toml", "publish": null,
                 "dependencies": [{"name": "core", "req": "=0.0.2", "kind": null}]},
                {"id": "core", "name": "core", "version": "0.0.2", "manifest_path": "/w/core/Cargo.toml", "publish": null,
                 "dependencies": []}
              ]
            }
        "#});
        assert_eq!(found, ["core", "app"]);
    }

    #[test]
    fn a_path_only_dev_dependency_does_not_order_publishes() {
        let found = names(indoc! {r#"
            {
              "workspace_root": "/w",
              "target_directory": "/w/target",
              "workspace_members": ["core", "app"],
              "packages": [
                {"id": "core", "name": "core", "version": "0.0.2", "manifest_path": "/w/core/Cargo.toml", "publish": null,
                 "dependencies": [{"name": "app", "req": "*", "kind": "dev"}]},
                {"id": "app", "name": "app", "version": "0.0.2", "manifest_path": "/w/app/Cargo.toml", "publish": null,
                 "dependencies": [{"name": "core", "req": "=0.0.2", "kind": null}]}
              ]
            }
        "#});
        assert_eq!(found, ["core", "app"]);
    }

    #[test]
    fn a_member_with_publish_false_is_left_out() {
        let found = names(indoc! {r#"
            {
              "workspace_root": "/w",
              "target_directory": "/w/target",
              "workspace_members": ["core", "xtask"],
              "packages": [
                {"id": "core", "name": "core", "version": "0.0.2", "manifest_path": "/w/core/Cargo.toml", "publish": ["crates-io"],
                 "dependencies": []},
                {"id": "xtask", "name": "xtask", "version": "0.1.0", "manifest_path": "/w/xtask/Cargo.toml", "publish": [],
                 "dependencies": [{"name": "core", "req": "*", "kind": null}]}
              ]
            }
        "#});
        assert_eq!(found, ["core"]);
    }

    #[test]
    fn versioned_dev_dependencies_both_ways_are_a_cycle() {
        let metadata: Metadata = serde_json::from_str(indoc! {r#"
            {
              "workspace_root": "/w",
              "target_directory": "/w/target",
              "workspace_members": ["a", "b"],
              "packages": [
                {"id": "a", "name": "a", "version": "0.1.0", "manifest_path": "/w/a/Cargo.toml", "publish": null,
                 "dependencies": [{"name": "b", "req": "^0.1", "kind": "dev"}]},
                {"id": "b", "name": "b", "version": "0.1.0", "manifest_path": "/w/b/Cargo.toml", "publish": null,
                 "dependencies": [{"name": "a", "req": "^0.1", "kind": "dev"}]}
              ]
            }
        "#})
        .unwrap();
        let error = in_publish_order(&metadata).unwrap_err();
        assert!(format!("{error:#}").contains("a -> b -> a"), "{error:#}");
    }

    /// The real `cargo metadata` resolves member globs, inherited versions,
    /// and `publish = false`.
    #[test]
    fn cargo_metadata_lists_the_publishing_members() {
        let root = TempDir::new().unwrap();
        let write = |path: &str, body: &str| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        };
        write(
            "Cargo.toml",
            indoc! {r#"
                [workspace]
                resolver = "3"
                members = ["crates/*"]

                [workspace.package]
                version = "0.0.2"
                edition = "2024"
            "#},
        );
        write(
            "crates/app/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-app"
                version.workspace = true
                edition.workspace = true

                [dependencies]
                demo-core = { version = "=0.0.2", path = "../core" }
            "#},
        );
        write("crates/app/src/lib.rs", "");
        write(
            "crates/core/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-core"
                version.workspace = true
                edition.workspace = true
            "#},
        );
        write("crates/core/src/lib.rs", "");
        write(
            "crates/xtask/Cargo.toml",
            indoc! {r#"
                [package]
                name = "xtask"
                version = "0.1.0"
                edition.workspace = true
                publish = false
            "#},
        );
        write("crates/xtask/src/main.rs", "fn main() {}");
        let manifest = root.path().join("Cargo.toml");
        assert!(is_virtual(&manifest).unwrap());
        assert!(!is_virtual(&root.path().join("crates/app/Cargo.toml")).unwrap());
        let found = members(&manifest).unwrap();
        let shown: Vec<(&str, &str)> = found
            .iter()
            .map(|member| (member.name.as_str(), member.version.as_str()))
            .collect();
        assert_eq!(shown, [("demo-core", "0.0.2"), ("demo-app", "0.0.2")]);
        assert_eq!(found[0].workspace_deps, Vec::<String>::new());
        assert_eq!(found[1].workspace_deps, ["demo-core"]);

        let ws = super::workspace_metadata(&manifest).unwrap();
        assert_eq!(ws.packages.len(), 3);
        let core = ws
            .packages
            .iter()
            .find(|pkg| pkg.name == "demo-core")
            .unwrap();
        assert_eq!(core.version, "0.0.2");
        assert!(core.targets.iter().any(|target| target.kind == ["lib"]));
    }

    #[test]
    fn parse_workspace_metadata_rejects_missing_or_empty_paths() {
        let missing = super::parse_workspace_metadata(indoc! {r#"
            {"workspace_root": "/w", "workspace_members": [], "packages": []}
        "#})
        .unwrap_err();
        assert!(
            format!("{missing:#}").contains("target_directory"),
            "{missing:#}"
        );

        let empty = super::parse_workspace_metadata(indoc! {r#"
            {"workspace_root": "", "target_directory": "/w/target", "workspace_members": [], "packages": []}
        "#})
        .unwrap_err();
        assert!(format!("{empty:#}").contains("workspace_root"), "{empty:#}");
    }

    #[test]
    fn explicit_zero_version_explicit_member_escaped_root_and_ownership_match_cargo() {
        let outer = TempDir::new().unwrap();
        let root = outer.path().join("proj[1]");
        let write = |rel: &str, body: &str| {
            let full = root.join(rel);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, body).unwrap();
        };
        write(
            "Cargo.toml",
            indoc! {r#"
                [workspace]
                resolver = "3"
                members = ["crates/explicit", "glob/*"]
                exclude = ["crates"]
            "#},
        );
        write(
            "crates/explicit/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-explicit"
                version = "0.0.0"
                edition = "2024"
            "#},
        );
        write("crates/explicit/src/lib.rs", "");
        write(
            "glob/found/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-glob"
                version = "0.1.0"
                edition = "2024"
            "#},
        );
        write("glob/found/src/lib.rs", "");
        write(
            "orphan/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-orphan"
                version = "0.1.0"
                edition = "2024"
            "#},
        );
        write("orphan/src/lib.rs", "");

        let found = members(&root.join("Cargo.toml")).unwrap();
        let names: Vec<&str> = found.iter().map(|member| member.name.as_str()).collect();
        assert_eq!(names, ["demo-explicit", "demo-glob"]);

        let orphan_err = members(&root.join("orphan/Cargo.toml")).unwrap_err();
        assert!(
            format!("{orphan_err:#}").contains("does not include it"),
            "{orphan_err:#}"
        );
    }
}
