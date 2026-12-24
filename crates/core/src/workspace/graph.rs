//! Workspace publish dependency graph, ecosystem lockfile checks, and
//! topological publish ordering.
//!
//! Only dependencies that matter at publish time enter this graph:
//!
//! - Cargo: normal and build dependencies (including target-specific tables)
//!   plus versioned `dev-dependencies`. Path-only `dev-dependencies` are
//!   omitted.
//! - Bun/npm: `dependencies`, `optionalDependencies`, and `peerDependencies`.
//!   `devDependencies` are omitted.
//!
//! A publishing package cannot depend on a workspace package that does not
//! publish. Cargo cycles fail at load; Bun cycles stay allowed and publish in
//! their `.config/ver.toml` order while non-cyclic packages publish in
//! dependency order.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use glob::{Pattern, glob};
use serde_json::Value;

use super::members;
use crate::config::{Config, PackageSpec};
use crate::publisher_spec::Publisher;

const NON_BUN_JS_LOCKFILES: [&str; 4] = [
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "npm-shrinkwrap.json",
];

/// Refuse a `package.json` package with no named `ecosystem` when a tracked
/// non-bun JavaScript lockfile exists between its directory and the repository
/// root without a tracked `bun.lock`.
///
/// # Errors
///
/// Returns an error naming the package and `ecosystems` when such a lockfile
/// is tracked.
pub fn verify_ecosystems(config: &Config, tracked: &[PathBuf]) -> Result<()> {
    let tracked_set: BTreeSet<String> = tracked.iter().map(|path| normalize_rel(path)).collect();
    for spec in &config.packages {
        if spec.ecosystem.is_some()
            || spec.marker
            || spec.path.file_name() != Some(OsStr::new("package.json"))
        {
            continue;
        }
        let start = spec.path.parent().unwrap_or_else(|| Path::new(""));
        let mut has_bun = false;
        let mut other_lock: Option<String> = None;
        for dir in start.ancestors() {
            if tracked_set.contains(&join_rel(dir, "bun.lock")) {
                has_bun = true;
                break;
            }
            if other_lock.is_none() {
                for candidate in NON_BUN_JS_LOCKFILES {
                    let rel = join_rel(dir, candidate);
                    if tracked_set.contains(&rel) {
                        other_lock = Some(rel);
                        break;
                    }
                }
            }
        }
        if !has_bun && let Some(other) = other_lock {
            bail!(
                "package {:?} at {} has tracked {other} with no bun.lock and no ecosystem; declare an entry under ecosystems and set ecosystem on this package",
                spec.name,
                spec.path.display()
            );
        }
    }
    Ok(())
}

/// Validate workspace publish dependencies for `config` in `root`:
///
/// - Refuse any publishing package with a counting dependency on a
///   non-publishing workspace package.
/// - Refuse any cycle of counting dependencies among publishing Cargo packages.
///
/// # Errors
///
/// Returns an error naming both packages on a non-publishing dependency, or
/// naming the cycle (`a -> b -> a`) on a Cargo cycle.
pub fn validate(config: &Config, root: &Path) -> Result<()> {
    let nodes = collect_workspace_nodes(config, root)?;
    check_non_publishing_deps(&nodes)?;
    check_cargo_cycles(&nodes)?;
    Ok(())
}

/// Return indices into `config.packages` in publish order (dependencies before
/// dependents), validating non-publishing dependencies and Cargo cycles first.
///
/// Non-cyclic packages always publish after the workspace packages they depend
/// on, whatever order `packages` lists. Members of a Bun dependency cycle stay
/// in their `.config/ver.toml` order.
///
/// # Errors
///
/// Returns an error under the conditions of [`validate`].
pub fn publish_order(config: &Config, root: &Path) -> Result<Vec<usize>> {
    let nodes = collect_workspace_nodes(config, root)?;
    check_non_publishing_deps(&nodes)?;
    check_cargo_cycles(&nodes)?;
    let count = config.packages.len();
    if count <= 1 {
        return Ok((0..count).collect());
    }
    let node_by_manifest: BTreeMap<&Path, &Node> = nodes
        .iter()
        .map(|node| (node.manifest.as_path(), node))
        .collect();
    let mut index_by_key: BTreeMap<(Stack, &str), usize> = BTreeMap::new();
    let mut pkg_nodes: Vec<Option<&Node>> = Vec::with_capacity(count);
    for (index, spec) in config.packages.iter().enumerate() {
        let manifest = root.join(&spec.path);
        let canonical = manifest.canonicalize().unwrap_or(manifest);
        let node = node_by_manifest.get(canonical.as_path()).copied();
        if let Some(node) = node {
            index_by_key.insert((node.kind, node.name.as_str()), index);
        }
        pkg_nodes.push(node);
    }
    let mut deps: Vec<Vec<usize>> = Vec::with_capacity(count);
    for (index, node) in pkg_nodes.into_iter().enumerate() {
        let mut node_deps = Vec::new();
        if let Some(node) = node
            && node.publishes
        {
            let mut seen = BTreeSet::new();
            for dep_name in &node.counting_deps {
                if let Some(&target) = index_by_key.get(&(node.kind, dep_name.as_str()))
                    && target != index
                    && seen.insert(target)
                {
                    node_deps.push(target);
                }
            }
        }
        deps.push(node_deps);
    }
    Ok(topo_order_with_cycles(&deps))
}

/// Return publish-ordering Cargo dependencies for each publishing Cargo
/// manifest declared in `config`, limited to other publishing Cargo crates in
/// `config`.
///
/// Maps each package's canonicalized manifest path to the sorted, deduplicated
/// crate names of sibling Cargo packages in `config` that must publish before
/// it.
///
/// # Errors
///
/// Returns an error when any Cargo workspace manifest cannot be read or
/// parsed.
pub fn cargo_package_deps(config: &Config, root: &Path) -> Result<BTreeMap<PathBuf, Vec<String>>> {
    let mut nodes = Vec::new();
    collect_cargo_nodes(config, root, &mut nodes)?;
    let publishing_crates: BTreeSet<&str> = nodes
        .iter()
        .filter(|node| node.publishes)
        .map(|node| node.name.as_str())
        .collect();
    let mut deps_by_manifest = BTreeMap::new();
    for node in &nodes {
        if !node.publishes {
            continue;
        }
        let deps: Vec<String> = node
            .counting_deps
            .iter()
            .filter(|dep| {
                dep.as_str() != node.name.as_str() && publishing_crates.contains(dep.as_str())
            })
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        deps_by_manifest.insert(node.manifest.clone(), deps);
    }
    Ok(deps_by_manifest)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stack {
    Cargo,
    Bun,
}

#[derive(Debug, Clone)]
struct Node {
    name: String,
    manifest: PathBuf,
    kind: Stack,
    publishes: bool,
    counting_deps: Vec<String>,
}

fn collect_workspace_nodes(config: &Config, root: &Path) -> Result<Vec<Node>> {
    let mut nodes = Vec::new();
    collect_cargo_nodes(config, root, &mut nodes)?;
    collect_bun_nodes(config, root, &mut nodes)?;
    Ok(nodes)
}

fn collect_cargo_nodes(config: &Config, root: &Path, out: &mut Vec<Node>) -> Result<()> {
    let mut seen = BTreeSet::new();
    let spec_by_manifest: BTreeMap<PathBuf, &PackageSpec> = config
        .packages
        .iter()
        .filter(|spec| !spec.marker && spec.path.file_name() == Some(OsStr::new("Cargo.toml")))
        .filter_map(|spec| {
            let path = root.join(&spec.path);
            path.is_file()
                .then(|| (path.canonicalize().unwrap_or(path), spec))
        })
        .collect();
    for manifest in spec_by_manifest.keys() {
        if seen.contains(manifest) {
            continue;
        }
        let cargo_list = members::cargo_nodes(manifest)?;
        for item in cargo_list {
            let canonical = item
                .manifest_path
                .canonicalize()
                .unwrap_or(item.manifest_path);
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let declared_release_only = spec_by_manifest.get(&canonical).is_some_and(|spec| {
                matches!(
                    Publisher::of_in(config, spec, root, root),
                    Ok(Publisher::ReleaseOnly)
                )
            });
            out.push(Node {
                name: item.name,
                manifest: canonical,
                kind: Stack::Cargo,
                publishes: item.publishes && !declared_release_only,
                counting_deps: item.counting_deps,
            });
        }
    }
    Ok(())
}

fn collect_bun_nodes(config: &Config, root: &Path, out: &mut Vec<Node>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for spec in &config.packages {
        if spec.marker || spec.path.file_name() != Some(OsStr::new("package.json")) {
            continue;
        }
        let manifest = root.join(&spec.path);
        if !manifest.is_file() {
            continue;
        }
        let canonical = manifest.canonicalize().unwrap_or(manifest);
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let parsed = read_package_json(&canonical, Some(&spec.name))?;
        let release_only = matches!(
            Publisher::of_in(config, spec, root, root),
            Ok(Publisher::ReleaseOnly)
        );
        out.push(Node {
            name: parsed.name,
            manifest: canonical,
            kind: Stack::Bun,
            publishes: !parsed.private && !release_only,
            counting_deps: parsed.counting_deps,
        });
    }
    let root_pkg = root.join("package.json");
    if root_pkg.is_file() {
        for member_manifest in js_workspace_manifests(root, &root_pkg)? {
            let canonical = member_manifest.canonicalize().unwrap_or(member_manifest);
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let parsed = read_package_json(&canonical, None)?;
            if parsed.name.is_empty() {
                continue;
            }
            out.push(Node {
                name: parsed.name,
                manifest: canonical,
                kind: Stack::Bun,
                publishes: !parsed.private,
                counting_deps: parsed.counting_deps,
            });
        }
    }
    Ok(())
}

struct ParsedPackageJson {
    name: String,
    private: bool,
    counting_deps: Vec<String>,
}

fn read_package_json(path: &Path, fallback_name: Option<&str>) -> Result<ParsedPackageJson> {
    let raw = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let json: Value =
        serde_json::from_str(&raw).with_context(|| format!("parse {}", path.display()))?;
    let name = json
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| fallback_name.map(str::to_owned))
        .unwrap_or_default();
    let private = json
        .get("private")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut counting_deps = Vec::new();
    for section in ["dependencies", "optionalDependencies", "peerDependencies"] {
        if let Some(table) = json.get(section).and_then(Value::as_object) {
            for (key, value) in table {
                let resolved = value
                    .as_str()
                    .and_then(npm_alias_target)
                    .unwrap_or(key.as_str());
                counting_deps.push(resolved.to_owned());
            }
        }
    }
    Ok(ParsedPackageJson {
        name,
        private,
        counting_deps,
    })
}

/// Resolve an npm alias (`"npm:pkg@^1.0.0"` or `"npm:@scope/pkg@^1.0.0"`) to
/// its real package name.
fn npm_alias_target(spec: &str) -> Option<&str> {
    let rest = spec.strip_prefix("npm:")?;
    if let Some(after_at) = rest.strip_prefix('@') {
        let (scope, after_scope) = after_at.split_once('/')?;
        let name = after_scope
            .split_once('@')
            .map_or(after_scope, |(name, _)| name);
        rest.get(..1 + scope.len() + 1 + name.len())
    } else {
        let name = rest.split_once('@').map_or(rest, |(name, _)| name);
        (!name.is_empty()).then_some(name)
    }
}

fn js_workspace_manifests(root: &Path, root_pkg: &Path) -> Result<Vec<PathBuf>> {
    let raw =
        fs::read_to_string(root_pkg).with_context(|| format!("read {}", root_pkg.display()))?;
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return Ok(Vec::new());
    };
    let patterns: Vec<&str> = match json.get("workspaces") {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
        Some(Value::Object(obj)) => obj
            .get("packages")
            .and_then(Value::as_array)
            .map_or_default(|items| items.iter().filter_map(Value::as_str).collect()),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) | None => {
            return Ok(Vec::new());
        }
    };
    let Some(root_str) = root.to_str() else {
        return Ok(Vec::new());
    };
    let escaped_root = Pattern::escape(root_str);
    let mut manifests = Vec::new();
    for pattern in patterns {
        let trimmed = pattern.trim_end_matches('/');
        if trimmed.is_empty() || trimmed.starts_with('!') {
            continue;
        }
        let full = format!("{escaped_root}/{trimmed}/package.json");
        let Ok(entries) = glob(&full) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.is_file() {
                manifests.push(entry);
            }
        }
    }
    manifests.sort();
    Ok(manifests)
}

fn check_non_publishing_deps(nodes: &[Node]) -> Result<()> {
    let by_key: BTreeMap<(Stack, &str), &Node> = nodes
        .iter()
        .map(|node| ((node.kind, node.name.as_str()), node))
        .collect();
    for node in nodes {
        if !node.publishes {
            continue;
        }
        for dep in &node.counting_deps {
            if let Some(target) = by_key.get(&(node.kind, dep.as_str()))
                && !target.publishes
            {
                bail!(
                    "package {:?} publishes, so it cannot depend on workspace package {:?}, which does not publish",
                    node.name,
                    target.name
                );
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisitMark {
    Visiting,
    Done,
}

fn check_cargo_cycles(nodes: &[Node]) -> Result<()> {
    let cargo_pub: Vec<&Node> = nodes
        .iter()
        .filter(|node| node.kind == Stack::Cargo && node.publishes)
        .collect();
    let index: BTreeMap<&str, usize> = cargo_pub
        .iter()
        .enumerate()
        .map(|(at, node)| (node.name.as_str(), at))
        .collect();
    let edges: Vec<Vec<usize>> = cargo_pub
        .iter()
        .map(|node| {
            node.counting_deps
                .iter()
                .filter_map(|dep| index.get(dep.as_str()).copied())
                .collect()
        })
        .collect();
    let mut marks = vec![None; cargo_pub.len()];
    let mut stack = Vec::new();
    for start in 0..cargo_pub.len() {
        if let Err(cycle) = dfs_cycle(start, &edges, &mut marks, &mut stack) {
            let names: Vec<&str> = cycle
                .iter()
                .filter_map(|&at| cargo_pub.get(at).map(|node| node.name.as_str()))
                .collect();
            bail!(
                "cargo packages depend on each other in a cycle, which cargo cannot publish: {}; a path-only development dependency breaks it",
                names.join(" -> ")
            );
        }
    }
    Ok(())
}

fn dfs_cycle(
    at: usize,
    edges: &[Vec<usize>],
    marks: &mut [Option<VisitMark>],
    stack: &mut Vec<usize>,
) -> Result<(), Vec<usize>> {
    match marks.get(at).copied().flatten() {
        Some(VisitMark::Done) => return Ok(()),
        Some(VisitMark::Visiting) => {
            let from = stack.iter().position(|&on| on == at).unwrap_or_default();
            let mut cycle = stack.get(from..).unwrap_or_default().to_vec();
            cycle.push(at);
            return Err(cycle);
        }
        None => {}
    }
    if let Some(mark) = marks.get_mut(at) {
        *mark = Some(VisitMark::Visiting);
    }
    stack.push(at);
    if let Some(neighbors) = edges.get(at) {
        for &next in neighbors {
            dfs_cycle(next, edges, marks, stack)?;
        }
    }
    stack.pop();
    if let Some(mark) = marks.get_mut(at) {
        *mark = Some(VisitMark::Done);
    }
    Ok(())
}

/// Order nodes `0..deps.len()` so every dependency `j` in `deps[i]` appears
/// before `i`, except when `i` and `j` share a strongly connected component
/// (cycle), in which case SCC members keep their original index order.
fn topo_order_with_cycles(deps: &[Vec<usize>]) -> Vec<usize> {
    let sccs = tarjan_sccs(deps);
    let comp_count = sccs.len();
    let mut comp_of = vec![0usize; deps.len()];
    let mut members_of: Vec<Vec<usize>> = Vec::with_capacity(comp_count);
    for (comp_id, mut members) in sccs.into_iter().enumerate() {
        members.sort_unstable();
        for &node in &members {
            if let Some(slot) = comp_of.get_mut(node) {
                *slot = comp_id;
            }
        }
        members_of.push(members);
    }
    let mut in_degree = vec![0usize; comp_count];
    let mut dependents: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); comp_count];
    for (node, node_deps) in deps.iter().enumerate() {
        let Some(&node_comp) = comp_of.get(node) else {
            continue;
        };
        for &dep in node_deps {
            let Some(&dep_comp) = comp_of.get(dep) else {
                continue;
            };
            if dep_comp != node_comp
                && dependents
                    .get_mut(dep_comp)
                    .is_some_and(|set| set.insert(node_comp))
                && let Some(degree) = in_degree.get_mut(node_comp)
            {
                *degree += 1;
            }
        }
    }
    let mut ready: BinaryHeap<Reverse<(usize, usize)>> = BinaryHeap::new();
    for (comp_id, (&degree, members)) in in_degree.iter().zip(&members_of).enumerate() {
        if degree == 0
            && let Some(&first_member) = members.first()
        {
            ready.push(Reverse((first_member, comp_id)));
        }
    }
    let mut order = Vec::with_capacity(deps.len());
    while let Some(Reverse((_, comp_id))) = ready.pop() {
        if let Some(members) = members_of.get(comp_id) {
            order.extend_from_slice(members);
        }
        let Some(next_comps) = dependents.get(comp_id) else {
            continue;
        };
        for &next in next_comps {
            if let Some(degree) = in_degree.get_mut(next) {
                *degree -= 1;
                if *degree == 0
                    && let Some(&first_member) =
                        members_of.get(next).and_then(|members| members.first())
                {
                    ready.push(Reverse((first_member, next)));
                }
            }
        }
    }
    order
}

struct Tarjan<'a> {
    deps: &'a [Vec<usize>],
    next_index: usize,
    indices: Vec<Option<usize>>,
    on_stack: Vec<bool>,
    stack: Vec<usize>,
    sccs: Vec<Vec<usize>>,
}

impl Tarjan<'_> {
    fn visit(&mut self, node: usize) -> usize {
        let current = self.next_index;
        self.next_index += 1;
        if let Some(slot) = self.indices.get_mut(node) {
            *slot = Some(current);
        }
        self.stack.push(node);
        if let Some(slot) = self.on_stack.get_mut(node) {
            *slot = true;
        }
        let mut low = current;
        let deps = self.deps;
        if let Some(neighbors) = deps.get(node) {
            for &next in neighbors {
                match self.indices.get(next).copied().flatten() {
                    None => {
                        let child_low = self.visit(next);
                        low = low.min(child_low);
                    }
                    Some(next_index) if self.on_stack.get(next) == Some(&true) => {
                        low = low.min(next_index);
                    }
                    Some(_) => {}
                }
            }
        }
        if low == current {
            let mut component = Vec::new();
            while let Some(popped) = self.stack.pop() {
                if let Some(slot) = self.on_stack.get_mut(popped) {
                    *slot = false;
                }
                component.push(popped);
                if popped == node {
                    break;
                }
            }
            self.sccs.push(component);
        }
        low
    }
}

fn tarjan_sccs(deps: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let count = deps.len();
    let mut state = Tarjan {
        deps,
        next_index: 0,
        indices: vec![None; count],
        on_stack: vec![false; count],
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for node in 0..count {
        if state.indices.get(node).copied().flatten().is_none() {
            state.visit(node);
        }
    }
    state.sccs
}

fn normalize_rel(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    raw.strip_prefix("./").unwrap_or(&raw).to_owned()
}

fn join_rel(dir: &Path, file: &str) -> String {
    let base = normalize_rel(dir);
    if base.is_empty() || base == "." {
        file.to_owned()
    } else {
        format!("{base}/{file}")
    }
}
