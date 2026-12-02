//! Check each crates.io crate's public API at the release type its pending
//! release allows.
//!
//! A release is a patch by default, and a real API break bumps the minor.
//! A crate whose next release is a patch must keep its public API intact.
//! For each eligible crate, `semver` builds locked rustdoc JSON for both the
//! current tree and the baseline release git tag, then runs
//! `cargo semver-checks --release-type minor` offline on the two files.
//! A crate whose next release bumps the minor may break its API, so `semver`
//! skips it.
//!
//! The rule covers 0.x only.
//! At 1.0 a break needs a major release.
//! Reaching 1.0 is an operator decision that revisits the rule, so a crate at
//! 1.0 or later fails the run.
//!
//! A crate that cargo-semver-checks cannot check gets no row.
//! That covers a crate with no library target and a proc-macro.
//! The 1.0 rule is about API breaks, so it does not apply to such a crate.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::TempDir;
use toml_edit::{DocumentMut, Item};
use verctl_core::config::Config;
use verctl_core::fragment::{Bump, Fragment};
use verctl_core::process;
use verctl_git::{self as git, FetchDefault};
use verctl_registry::{self as registry, Check};

use crate::{publish, publisher, release};

/// How long one rustdoc build or semver diff may run.
pub const CHECK_TIMEOUT: Duration = Duration::from_mins(30);

/// How long `cargo metadata --no-deps --offline` may run.
const METADATA_TIMEOUT: Duration = Duration::from_mins(2);

/// Extra `RUSTFLAGS` matching `cargo-semver-checks` rustdoc builds.
const EXTRA_RUSTFLAGS: &[&str] = &["--cap-lints=warn", "-Awarnings"];

/// Extra `RUSTDOCFLAGS` matching `cargo-semver-checks` rustdoc JSON builds.
const EXTRA_RUSTDOCFLAGS: &[&str] = &[
    "-Z",
    "unstable-options",
    "--document-private-items",
    "--document-hidden-items",
    "--output-format=json",
    "--cap-lints=allow",
];

/// Cargo's ASCII unit separator for `CARGO_ENCODED_RUST*FLAGS`.
const ENCODED_SEPARATOR: char = '\x1f';

/// What `semver` decided for one crate.
///
/// Not `#[non_exhaustive]`: the binary prints a label for every variant, and
/// an exhaustive match makes a new variant fail the build until it has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    /// Checked with `--release-type minor`, and no lint failed.
    Passed,
    /// Checked with `--release-type minor`, and a lint failed.
    Failed,
    /// A pending fragment bumps the package's minor or major.
    MinorPending,
    /// The package's release is a patch that a `patch!` fragment marks. Either
    /// the fragment is pending, or the Version PR consumed it and gave the
    /// version's CHANGELOG section the Breaking heading. The API break ships
    /// as a patch on purpose, for that release.
    BreakingPatch,
    /// The manifest's major.minor differs from the baseline's: the Version PR
    /// already moved it.
    VersionMoved,
    /// crates.io has no release to compare against.
    Unpublished,
}

/// One crate's row in the `semver` report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Row {
    /// The crate name on crates.io.
    pub name: String,
    /// The verctl package that releases it.
    pub package: String,
    /// The version in its manifest.
    pub version: String,
    /// The release it is compared against, when crates.io has one.
    pub baseline: Option<String>,
    /// What `semver` decided.
    pub decision: Decision,
}

/// One crate before its check runs.
struct Target {
    /// Its row, whose decision is final when `check` is false.
    line: Row,
    manifest: PathBuf,
    /// Whether to run the check.
    check: bool,
}

/// Check every crates.io crate whose next release is a patch, and report
/// every crate with the decision taken.
///
/// The next release of a package is a patch unless a fragment in `fragments`
/// bumps it further.
/// It is also not a patch when the major.minor in its manifest already differs
/// from the crates.io baseline.
/// Each publishing member counts a workspace package once.
/// The report leaves out any crate that `checkable` rejects.
///
/// # Errors
///
/// Returns an error when:
///
/// - The plan, a manifest, a publisher, or the crates.io index cannot be read.
/// - A crate is at 1.0 or later.
/// - Any check fails or cannot run, in which case the error lists each failed
///   crate.
pub fn run(config: &Config, root: &Path, fragments: &[Fragment]) -> Result<Vec<Row>> {
    let planned = plan(config, root, fragments)?;
    if !planned.iter().any(|target| target.check) {
        return Ok(planned.into_iter().map(|target| target.line).collect());
    }
    let mut runner = SemverRunner {
        config,
        root,
        fetch: FetchDefault::from_env(),
        current_workspaces: Vec::new(),
        baselines: BTreeMap::new(),
    };
    let mut lines = Vec::with_capacity(planned.len());
    let mut failed = Vec::new();
    for mut target in planned {
        if target.check {
            target.line.decision = match runner.check_target(&target) {
                Ok(()) => Decision::Passed,
                Err(detail) => {
                    failed.push(format!(
                        "{}@{} ({detail})",
                        target.line.name, target.line.version
                    ));
                    Decision::Failed
                }
            };
        }
        lines.push(target.line);
    }
    if !failed.is_empty() {
        bail!(
            "cargo semver-checks did not pass for {}. A failed lint is an API break in a crate whose next release is a patch: if it is intended, add a minor fragment, or bump the package by `patch!` to ship it in this patch. Any other failure is the tool's, shown above",
            failed.join(", ")
        );
    }
    Ok(lines)
}

/// Whether a workspace carries a `Cargo.lock` file and should build with
/// `--locked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockfileMode {
    Locked,
    Unlocked,
}

/// Extracted source tree and shared target directory for one baseline release
/// tag.
struct BaselineTree {
    _temp: TempDir,
    root: PathBuf,
    target_dir: PathBuf,
    workspaces: Vec<WorkspaceMetadata>,
}

/// Offline `cargo metadata --no-deps` view of one Cargo workspace.
#[derive(Debug, Clone)]
struct WorkspaceMetadata {
    workspace_root: PathBuf,
    target_directory: PathBuf,
    lockfile: LockfileMode,
    packages: BTreeMap<String, CrateBuildInfo>,
}

/// What `cargo doc` needs to generate rustdoc JSON for one library crate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CrateBuildInfo {
    name: String,
    manifest_path: PathBuf,
    lib_json_stem: String,
    features: Vec<String>,
}

/// Raw JSON schema read from `cargo metadata --format-version 1 --no-deps
/// --offline`.
#[derive(Deserialize)]
struct CargoMetadata {
    workspace_root: PathBuf,
    target_directory: PathBuf,
    workspace_members: Vec<String>,
    packages: Vec<CargoPackage>,
}

#[derive(Deserialize)]
struct CargoPackage {
    id: String,
    name: String,
    manifest_path: PathBuf,
    features: BTreeMap<String, Vec<String>>,
    targets: Vec<CargoTarget>,
}

#[derive(Deserialize)]
struct CargoTarget {
    name: String,
    kind: Vec<String>,
}

/// Shared caches for one `verctl semver` invocation so workspace metadata and
/// baseline tag trees are loaded once per tree.
struct SemverRunner<'a> {
    config: &'a Config,
    root: &'a Path,
    fetch: FetchDefault,
    current_workspaces: Vec<WorkspaceMetadata>,
    baselines: BTreeMap<String, BaselineTree>,
}

impl SemverRunner<'_> {
    fn check_target(&mut self, target: &Target) -> Result<(), String> {
        self.check_target_inner(target)
            .map_err(|error| first_line(&format!("{error:#}")).to_owned())
    }

    fn check_target_inner(&mut self, target: &Target) -> Result<()> {
        let crate_name = &target.line.name;
        let baseline_version = target.line.baseline.as_deref().unwrap_or_default();
        let (current_target_base, current_lockfile, current_info) =
            resolve_crate(&target.manifest, crate_name, &mut self.current_workspaces)?;
        let current_target_dir = current_target_base.join("verctl-semver").join("current");
        let current_json =
            build_rustdoc_json(&current_info, current_lockfile, &current_target_dir)?;

        let tag = self
            .config
            .tags
            .render(baseline_version, Some(&target.line.package))?;
        let baseline_tree = match self.baselines.entry(tag.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let temp = TempDir::new().context("create temporary directory for baseline tag")?;
                let extracted_root =
                    git::extract_tag_tree(self.root, &tag, temp.path(), &self.fetch)?;
                let target_dir = current_target_base
                    .join("verctl-semver")
                    .join(format!("baseline-{}", sanitize_tag(&tag)));
                entry.insert(BaselineTree {
                    _temp: temp,
                    root: extracted_root,
                    target_dir,
                    workspaces: Vec::new(),
                })
            }
        };

        let baseline_manifest =
            locate_baseline_manifest(self.root, &target.manifest, &baseline_tree.root, crate_name)?;
        let (_, baseline_lockfile, baseline_info) = resolve_crate(
            &baseline_manifest,
            crate_name,
            &mut baseline_tree.workspaces,
        )?;
        let baseline_json =
            build_rustdoc_json(&baseline_info, baseline_lockfile, &baseline_tree.target_dir)?;

        let argv = diff_argv(&current_json, &baseline_json, crate_name);
        process::run_inherit(&argv, CHECK_TIMEOUT)?;
        Ok(())
    }
}

/// Resolve `crate_name` in the workspace containing `manifest`, reusing any
/// cached offline metadata whose workspace already covers `manifest`.
fn resolve_crate(
    manifest: &Path,
    crate_name: &str,
    cache: &mut Vec<WorkspaceMetadata>,
) -> Result<(PathBuf, LockfileMode, CrateBuildInfo)> {
    let canonical = manifest
        .canonicalize()
        .unwrap_or_else(|_| manifest.to_path_buf());
    if let Some(found) = cache.iter().find_map(|meta| {
        canonical
            .starts_with(&meta.workspace_root)
            .then(|| meta.packages.get(crate_name))
            .flatten()
            .map(|info| (meta.target_directory.clone(), meta.lockfile, info.clone()))
    }) {
        return Ok(found);
    }
    let loaded = load_workspace_metadata(manifest)?;
    let info = loaded
        .packages
        .get(crate_name)
        .cloned()
        .with_context(|| format!("crate {crate_name} not found in {}", manifest.display()))?;
    let result = (loaded.target_directory.clone(), loaded.lockfile, info);
    cache.push(loaded);
    Ok(result)
}

/// Find the manifest inside `baseline_root` for `crate_name`.
///
/// Checks the same relative path first, then `baseline_root/Cargo.toml` when it
/// declares `[workspace]` or `[package].name == crate_name`, and finally walks
/// `baseline_root` (skipping `.git` and `target`) to locate a moved crate.
fn locate_baseline_manifest(
    root: &Path,
    manifest: &Path,
    baseline_root: &Path,
    crate_name: &str,
) -> Result<PathBuf> {
    if let Ok(rel) = manifest.strip_prefix(root) {
        let same = baseline_root.join(rel);
        if same.is_file()
            && read_manifest_doc(&same).is_some_and(|doc| package_name_in(&doc) == Some(crate_name))
        {
            return Ok(same);
        }
    }
    if let Some(found) = find_manifest_for_crate(baseline_root, crate_name) {
        return Ok(found);
    }
    let root_manifest = baseline_root.join("Cargo.toml");
    if root_manifest.is_file() && manifest_matches_or_workspace(&root_manifest, crate_name) {
        return Ok(root_manifest);
    }
    bail!(
        "no Cargo.toml for crate {crate_name} found in baseline tree {}",
        baseline_root.display()
    );
}

fn manifest_matches_or_workspace(manifest: &Path, crate_name: &str) -> bool {
    read_manifest_doc(manifest).is_some_and(|doc| {
        doc.contains_key("workspace") || package_name_in(&doc) == Some(crate_name)
    })
}

fn find_manifest_for_crate(dir: &Path, crate_name: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if file_name == ".git" || file_name == "target" {
                continue;
            }
            if path.is_dir() {
                subdirs.push(path);
            } else if file_name == "Cargo.toml"
                && read_manifest_doc(&path)
                    .is_some_and(|doc| package_name_in(&doc) == Some(crate_name))
            {
                return Some(path);
            }
        }
        subdirs.sort();
        stack.extend(subdirs.into_iter().rev());
    }
    None
}

fn read_manifest_doc(manifest: &Path) -> Option<DocumentMut> {
    fs::read_to_string(manifest).ok()?.parse().ok()
}

fn package_name_in(doc: &DocumentMut) -> Option<&str> {
    doc.get("package")?.get("name")?.as_str()
}

fn load_workspace_metadata(manifest: &Path) -> Result<WorkspaceMetadata> {
    let argv = process::argv(&[
        "cargo",
        "metadata",
        "--manifest-path",
        &manifest.display().to_string(),
        "--format-version",
        "1",
        "--no-deps",
        "--offline",
    ]);
    let raw = process::run_limited(&argv, &[], METADATA_TIMEOUT)
        .with_context(|| format!("read cargo metadata for {}", manifest.display()))?;
    parse_workspace_metadata(&raw)
}

fn parse_workspace_metadata(raw: &str) -> Result<WorkspaceMetadata> {
    let metadata: CargoMetadata = serde_json::from_str(raw).context("parse cargo metadata JSON")?;
    let lockfile = if metadata.workspace_root.join("Cargo.lock").is_file() {
        LockfileMode::Locked
    } else {
        LockfileMode::Unlocked
    };
    let mut packages = BTreeMap::new();
    for pkg in metadata.packages {
        if !metadata.workspace_members.contains(&pkg.id) {
            continue;
        }
        let Some(lib_target) = pkg
            .targets
            .iter()
            .find(|target| is_checkable_lib_target(&target.kind))
        else {
            continue;
        };
        let features = heuristic_features(pkg.features.keys().map(String::as_str));
        packages.insert(
            pkg.name.clone(),
            CrateBuildInfo {
                name: pkg.name,
                manifest_path: pkg.manifest_path,
                lib_json_stem: lib_target.name.replace('-', "_"),
                features,
            },
        );
    }
    let workspace_root = metadata
        .workspace_root
        .canonicalize()
        .unwrap_or(metadata.workspace_root);
    Ok(WorkspaceMetadata {
        workspace_root,
        target_directory: metadata.target_directory,
        lockfile,
        packages,
    })
}

/// Library-like Cargo target kinds that `cargo-semver-checks` inspects,
/// excluding `proc-macro`.
fn is_checkable_lib_target(kinds: &[String]) -> bool {
    let has_lib = kinds.iter().any(|kind| {
        matches!(
            kind.as_str(),
            "lib" | "rlib" | "dylib" | "cdylib" | "staticlib"
        )
    });
    let is_proc_macro = kinds.iter().any(|kind| kind == "proc-macro");
    has_lib && !is_proc_macro
}

/// Filter features matching `cargo-semver-checks`'s default heuristic: exclude
/// `default`, `unstable`, `nightly`, `bench`, `no_std`, and any feature
/// starting with `_`, `unstable-`, or `unstable_`.
fn heuristic_features<'a>(declared: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut selected: Vec<String> = declared
        .into_iter()
        .filter(|name| {
            !matches!(
                *name,
                "default" | "unstable" | "nightly" | "bench" | "no_std"
            ) && !name.starts_with('_')
                && !name.starts_with("unstable-")
                && !name.starts_with("unstable_")
        })
        .map(str::to_owned)
        .collect();
    selected.sort();
    selected.dedup();
    selected
}

fn build_rustdoc_json(
    info: &CrateBuildInfo,
    lockfile: LockfileMode,
    target_dir: &Path,
) -> Result<PathBuf> {
    let argv = cargo_doc_argv(info, lockfile, target_dir);
    let owned_env = rustdoc_env(|key| env::var(key).ok());
    let env_refs: Vec<(&str, &str)> = owned_env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    process::run_inherit_env(&argv, &env_refs, CHECK_TIMEOUT)
        .with_context(|| format!("build rustdoc JSON for {}", info.name))?;
    let target_triple = configured_build_target();
    let json_path = rustdoc_json_path(target_dir, target_triple.as_deref(), &info.lib_json_stem);
    ensure!(
        json_path.is_file(),
        "expected rustdoc JSON at {} after building {}",
        json_path.display(),
        info.name
    );
    Ok(json_path)
}

/// Resolve the active Cargo build target triple from `CARGO_BUILD_TARGET` or
/// `cargo config get build.target` (matching Cargo's own precedence).
fn configured_build_target() -> Option<String> {
    if let Some(triple) = env::var("CARGO_BUILD_TARGET")
        .ok()
        .filter(|value| !value.is_empty())
    {
        return Some(triple);
    }
    let argv = process::argv(&[
        "cargo",
        "config",
        "-Zunstable-options",
        "--color=never",
        "get",
        "--format=json-value",
        "build.target",
    ]);
    let raw = process::run_limited(&argv, &[("RUSTC_BOOTSTRAP", "1")], METADATA_TIMEOUT).ok()?;
    parse_build_target_json(&raw)
}

fn parse_build_target_json(raw: &str) -> Option<String> {
    let value: Value = serde_json::from_str(raw.trim()).ok()?;
    match value {
        Value::String(triple) if !triple.is_empty() => Some(triple),
        Value::Array(items) => items
            .into_iter()
            .find_map(|item| item.as_str().filter(|s| !s.is_empty()).map(str::to_owned)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            None
        }
    }
}

fn cargo_doc_argv(info: &CrateBuildInfo, lockfile: LockfileMode, target_dir: &Path) -> Vec<String> {
    let mut argv = process::argv(&[
        "cargo",
        "doc",
        "--manifest-path",
        &info.manifest_path.display().to_string(),
        "--package",
        &info.name,
        "--lib",
        "--no-deps",
        "--target-dir",
        &target_dir.display().to_string(),
    ]);
    if lockfile == LockfileMode::Locked {
        argv.push("--locked".to_owned());
    }
    if !info.features.is_empty() {
        argv.push("--features".to_owned());
        argv.push(info.features.join(","));
    }
    argv
}

fn diff_argv(current_json: &Path, baseline_json: &Path, crate_name: &str) -> Vec<String> {
    process::argv(&[
        "cargo",
        "semver-checks",
        "--current-rustdoc",
        &current_json.display().to_string(),
        "--baseline-rustdoc",
        &baseline_json.display().to_string(),
        "--package",
        crate_name,
        "--release-type",
        "minor",
    ])
}

fn rustdoc_json_path(
    target_dir: &Path,
    build_target: Option<&str>,
    lib_json_stem: &str,
) -> PathBuf {
    let base = build_target.map_or_else(
        || target_dir.to_path_buf(),
        |triple| target_dir.join(triple),
    );
    base.join("doc").join(format!("{lib_json_stem}.json"))
}

/// Environment overrides for `cargo doc` rustdoc JSON generation.
///
/// Honors `CARGO_ENCODED_RUST*FLAGS` when already present in the caller's
/// environment so Cargo's higher-precedence encoded variables never shadow the
/// required rustdoc JSON flags.
fn rustdoc_env(read_var: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut vars = vec![("RUSTC_BOOTSTRAP".to_owned(), "1".to_owned())];
    vars.push(extend_flag_var(
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTFLAGS",
        "CARGO_BUILD_RUSTFLAGS",
        EXTRA_RUSTFLAGS,
        &read_var,
    ));
    vars.push(extend_flag_var(
        "CARGO_ENCODED_RUSTDOCFLAGS",
        "RUSTDOCFLAGS",
        "CARGO_BUILD_RUSTDOCFLAGS",
        EXTRA_RUSTDOCFLAGS,
        &read_var,
    ));
    vars
}

fn extend_flag_var(
    encoded_key: &str,
    plain_key: &str,
    config_key: &str,
    extra: &[&str],
    read_var: &impl Fn(&str) -> Option<String>,
) -> (String, String) {
    if let Some(existing) = read_var(encoded_key) {
        let mut combined = existing;
        for flag in extra {
            if !combined.is_empty() {
                combined.push(ENCODED_SEPARATOR);
            }
            combined.push_str(flag);
        }
        return (encoded_key.to_owned(), combined);
    }
    let existing = read_var(plain_key)
        .filter(|value| !value.is_empty())
        .or_else(|| read_var(config_key).filter(|value| !value.is_empty()));
    let suffix = extra.join(" ");
    let value = match existing {
        Some(prefix) => format!("{prefix} {suffix}"),
        None => suffix,
    };
    (plain_key.to_owned(), value)
}

/// Path-safe directory segment for a git tag name.
fn sanitize_tag(tag: &str) -> String {
    tag.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

/// The first line of `text`, or nothing.
fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn plan(config: &Config, root: &Path, fragments: &[Fragment]) -> Result<Vec<Target>> {
    let planned = publish::plan(config, root)?;
    let mut crates = Vec::new();
    for (spec, entry) in config.packages.iter().zip(&planned.packages) {
        if entry.argv.is_empty() {
            continue;
        }
        let bump = pending_bump(fragments, &entry.name);
        let pending_mark = marked_breaking(fragments, &entry.name);
        let changelog = read_changelog(&spec.changelog_path(root))?;
        for upload in publisher::uploads(config, spec, root, entry)? {
            let Check::CratesIo { name } = &upload.check else {
                continue;
            };
            if !checkable(&upload.manifest)? {
                continue;
            }
            let version = Version::parse(&upload.version)
                .with_context(|| format!("{name}: semver {:?}", upload.version))?;
            let baseline = registry::crates_io_baseline(registry::CRATES_IO_INDEX, name, &version)?;
            let breaking = if pending_mark
                || released_mark(&changelog, &entry.name, &version, baseline.as_ref())
            {
                BreakingMark::Marked
            } else {
                BreakingMark::None
            };
            let skip = skip_reason(name, bump, breaking, &version, baseline.as_ref())?;
            crates.push(Target {
                line: Row {
                    name: name.clone(),
                    package: entry.name.clone(),
                    version: upload.version.clone(),
                    baseline: baseline.as_ref().map(Version::to_string),
                    decision: skip.clone().unwrap_or(Decision::Passed),
                },
                manifest: upload.manifest,
                check: skip.is_none(),
            });
        }
    }
    Ok(crates)
}

/// Whether the package in `manifest` has a library target, as Cargo resolves
/// it: an explicit `[lib]` table, or `src/lib.rs` found by
/// [target auto-discovery] unless `package.autolib` is `false`.
///
/// [target auto-discovery]: https://doc.rust-lang.org/cargo/reference/cargo-targets.html#target-auto-discovery
fn has_library(manifest: &Path) -> Result<bool> {
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let document = raw
        .parse::<DocumentMut>()
        .with_context(|| manifest.display().to_string())?;
    if document.contains_key("lib") {
        return Ok(true);
    }
    let autolib = document
        .get("package")
        .and_then(|package| package.get("autolib"))
        .and_then(Item::as_bool)
        .unwrap_or(true);
    let dir = manifest.parent().unwrap_or_else(|| Path::new("."));
    Ok(autolib && dir.join("src").join("lib.rs").is_file())
}

/// Whether cargo-semver-checks can check the crate in `manifest`: it has a
/// library target, as [`has_library`] resolves it, that is not a
/// proc-macro. cargo-semver-checks 0.51.0 leaves out a proc-macro
/// (`is_lib_like_checkable_target`) and refuses to run with nothing left.
fn checkable(manifest: &Path) -> Result<bool> {
    if !has_library(manifest)? {
        return Ok(false);
    }
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let document = raw
        .parse::<DocumentMut>()
        .with_context(|| manifest.display().to_string())?;
    // Cargo still reads the old `proc_macro` spelling.
    let proc_macro = ["proc-macro", "proc_macro"].iter().any(|key| {
        document
            .get("lib")
            .and_then(|lib| lib.get(key))
            .and_then(Item::as_bool)
            == Some(true)
    });
    Ok(!proc_macro)
}

/// The largest bump any fragment requests for `package`, or [`Bump::None`].
fn pending_bump(fragments: &[Fragment], package: &str) -> Bump {
    fragments
        .iter()
        .flat_map(|fragment| &fragment.packages)
        .filter(|named| named.name == package)
        .map(|named| named.bump)
        .max()
        .unwrap_or(Bump::None)
}

/// The package CHANGELOG at `path`, or nothing when the file does not exist.
fn read_changelog(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(body) => Ok(body),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

/// Whether the Version PR already wrote a `patch!` release: `version` is above
/// `baseline` in the same minor, and the CHANGELOG section of some version `v`
/// with `baseline < v <= version` contains the Breaking heading.
/// The baseline is the last stable release, so the sections of a pre-release
/// train above it are all in the compared delta, and each one's mark counts.
/// The Version PR consumed the fragments, so the sections are where the mark is
/// left until a stable release at or above the train reaches crates.io and
/// becomes the baseline.
fn released_mark(
    changelog: &str,
    package: &str,
    version: &Version,
    baseline: Option<&Version>,
) -> bool {
    let heading = format!("### {}", release::BREAKING);
    let Some(baseline) = baseline else {
        return false;
    };
    if (version.major, version.minor) != (baseline.major, baseline.minor) {
        return false;
    }
    release::changelog_versions(changelog, package)
        .into_iter()
        .filter(|listed| {
            Version::parse(listed).is_ok_and(|listed| listed > *baseline && listed <= *version)
        })
        .filter_map(|listed| release::changelog_section_for(changelog, package, listed))
        .any(|section| section.lines().any(|line| line.trim() == heading))
}

/// Whether a fragment in `fragments` bumps `package` by `patch!`.
fn marked_breaking(fragments: &[Fragment], package: &str) -> bool {
    fragments
        .iter()
        .flat_map(|fragment| &fragment.packages)
        .any(|named| named.name == package && named.breaking)
}

#[derive(Clone, Copy)]
enum BreakingMark {
    None,
    Marked,
}

/// Why a crate at `version` whose package has `bump` pending, marked `patch!`
/// when `breaking` is [`BreakingMark::Marked`], is not checked against
/// `baseline`, or `None` when it is checked.
fn skip_reason(
    name: &str,
    bump: Bump,
    breaking: BreakingMark,
    version: &Version,
    baseline: Option<&Version>,
) -> Result<Option<Decision>> {
    if version.major >= 1 {
        bail!(
            "{name} is at {version}: the release-type rule covers 0.x only, and reaching 1.0 needs the rule revisited"
        );
    }
    let Some(baseline) = baseline else {
        return Ok(Some(Decision::Unpublished));
    };
    if bump >= Bump::Minor {
        return Ok(Some(Decision::MinorPending));
    }
    if matches!(breaking, BreakingMark::Marked) {
        return Ok(Some(Decision::BreakingPatch));
    }
    if (baseline.major, baseline.minor) != (version.major, version.minor) {
        return Ok(Some(Decision::VersionMoved));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    use indoc::{formatdoc, indoc};
    use semver::Version;
    use tempfile::TempDir;
    use verctl_core::config::Config;
    use verctl_core::fragment::{Bump, Fragment, PackageBump};
    use verctl_git::FetchDefault;

    use super::{
        BreakingMark, CrateBuildInfo, Decision, LockfileMode, Row, SemverRunner, Target,
        cargo_doc_argv, checkable, diff_argv, has_library, heuristic_features,
        locate_baseline_manifest, marked_breaking, parse_build_target_json,
        parse_workspace_metadata, pending_bump, released_mark, rustdoc_env, rustdoc_json_path,
        sanitize_tag, skip_reason,
    };
    use crate::test_git;

    /// Declarative temporary repository fixture backed by `crate::test_git`.
    struct RepoFixture {
        dir: TempDir,
    }

    impl RepoFixture {
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = TempDir::new().unwrap();
            test_git::init(dir.path());
            let fixture = Self { dir };
            fixture.write_all(files);
            fixture
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn write_all(&self, files: &[(&str, &str)]) {
            for (rel, content) in files {
                let path = self.dir.path().join(rel);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::write(path, content).unwrap();
            }
        }

        fn commit_tag(&self, tag: &str) {
            test_git::git(self.dir.path(), &["add", "-A"]);
            test_git::git(self.dir.path(), &["commit", "-q", "-m", tag]);
            test_git::git(self.dir.path(), &["tag", tag]);
        }
    }

    fn version(raw: &str) -> Version {
        Version::parse(raw).unwrap()
    }

    fn skip(bump: Bump, current: &str, baseline: Option<&str>) -> Option<Decision> {
        skip_marked(bump, BreakingMark::None, current, baseline)
    }

    fn skip_marked(
        bump: Bump,
        breaking: BreakingMark,
        current: &str,
        baseline: Option<&str>,
    ) -> Option<Decision> {
        skip_reason(
            "demo",
            bump,
            breaking,
            &version(current),
            baseline.map(version).as_ref(),
        )
        .unwrap()
    }

    #[test]
    fn a_patch_release_is_checked_at_0_0_z_and_0_y_z() {
        assert_eq!(skip(Bump::Patch, "0.0.2", Some("0.0.2")), None);
        assert_eq!(skip(Bump::None, "0.4.10", Some("0.4.10")), None);
        assert_eq!(skip(Bump::Patch, "0.4.11", Some("0.4.10")), None);
    }

    #[test]
    fn a_pending_minor_fragment_skips_the_check() {
        assert_eq!(
            skip(Bump::Minor, "0.0.2", Some("0.0.2")),
            Some(Decision::MinorPending)
        );
    }

    /// The mark lasts as long as its fragment: once the Version PR consumed
    /// it, the next patch is checked again.
    #[test]
    fn a_patch_bang_fragment_skips_the_check_for_its_release_only() {
        assert_eq!(
            skip_marked(Bump::Patch, BreakingMark::Marked, "0.8.0", Some("0.8.0")),
            Some(Decision::BreakingPatch)
        );
        assert_eq!(
            skip_marked(Bump::Patch, BreakingMark::None, "0.8.1", Some("0.8.1")),
            None
        );
    }

    /// On the Version PR the fragment is gone, the manifest is one patch above
    /// crates.io, and the new section carries the Breaking heading. Once
    /// crates.io has that version, the same section does not count.
    #[test]
    fn the_version_pr_finds_the_mark_in_its_changelog_section() {
        let changelog = indoc! {"
            # Changelog

            ## verctl 0.8.1

            ### Breaking

            - Replace a public field.

            ## verctl 0.8.0

            - Earlier.
        "};
        let v081 = version("0.8.1");
        assert!(released_mark(
            changelog,
            "verctl",
            &v081,
            Some(&version("0.8.0"))
        ));
        assert!(!released_mark(changelog, "verctl", &v081, Some(&v081)));
        assert!(!released_mark(changelog, "verctl", &v081, None));
        let minor = indoc! {"
            ## verctl 0.9.0

            ### Breaking

            - Replace a public field.
        "};
        assert!(!released_mark(
            minor,
            "verctl",
            &version("0.9.0"),
            Some(&version("0.8.0"))
        ));
        assert!(!released_mark(
            changelog,
            "verctl",
            &version("0.8.0"),
            Some(&version("0.7.4"))
        ));
    }

    /// The baseline is the last stable release, so the Breaking sections of
    /// the pre-release train above it are in the compared delta: the mark
    /// applies to the train's last release, and ends at the baseline.
    #[test]
    fn the_mark_of_an_earlier_release_in_the_train_counts() {
        let changelog = indoc! {"
            # Changelog

            ## verctl 0.8.6-rc.5

            - Fixed.

            ## verctl 0.8.6-rc.3

            - Changed.

            ## verctl 0.8.6-rc.2

            ### Breaking

            - Replace a public field.

            ## verctl 0.8.6-rc.1

            - First.

            ## verctl 0.8.5

            ### Breaking

            - Released with the baseline.

            ## verctl 0.8.4

            ### Breaking

            - Earlier still.
        "};
        let rc5 = version("0.8.6-rc.5");
        assert!(released_mark(
            changelog,
            "verctl",
            &rc5,
            Some(&version("0.8.5"))
        ));
        assert!(!released_mark(
            changelog,
            "verctl",
            &version("0.8.6-rc.1"),
            Some(&version("0.8.5"))
        ));
        let below = indoc! {"
            ## verctl 0.8.6-rc.5

            - Fixed.

            ## verctl 0.8.5

            ### Breaking

            - Released with the baseline.

            ## verctl 0.8.4

            ### Breaking

            - Earlier still.
        "};
        assert!(!released_mark(
            below,
            "verctl",
            &rc5,
            Some(&version("0.8.5"))
        ));
        assert!(!released_mark(
            changelog,
            "verctl",
            &rc5,
            Some(&version("0.7.9"))
        ));
    }

    #[test]
    fn a_minor_beside_the_mark_keeps_its_own_decision() {
        assert_eq!(
            skip_marked(Bump::Minor, BreakingMark::Marked, "0.8.0", Some("0.8.0")),
            Some(Decision::MinorPending)
        );
    }

    #[test]
    fn the_mark_counts_only_for_the_package_it_names() {
        let fragment = Fragment {
            path: "f.md".into(),
            packages: vec![
                PackageBump {
                    name: "demo-core".into(),
                    bump: Bump::Patch,
                    breaking: true,
                },
                PackageBump {
                    name: "demo-cli".into(),
                    bump: Bump::Patch,
                    breaking: false,
                },
            ],
            summary: String::new(),
            group: None,
        };
        let fragments = [fragment];
        assert!(marked_breaking(&fragments, "demo-core"));
        assert!(!marked_breaking(&fragments, "demo-cli"));
        assert!(!marked_breaking(&fragments, "other"));
    }

    #[test]
    fn a_version_pr_that_moved_the_minor_skips_the_check() {
        assert_eq!(
            skip(Bump::None, "0.1.0", Some("0.0.2")),
            Some(Decision::VersionMoved)
        );
        assert_eq!(
            skip(Bump::None, "0.5.0", Some("0.4.10")),
            Some(Decision::VersionMoved)
        );
    }

    #[test]
    fn a_crate_with_no_release_is_not_checked() {
        assert_eq!(
            skip(Bump::Patch, "0.0.1", None),
            Some(Decision::Unpublished)
        );
    }

    #[test]
    fn only_a_library_that_is_not_a_proc_macro_is_checkable() {
        let crate_with = |manifest: &str, source: &str| {
            let dir = TempDir::new().unwrap();
            fs::create_dir_all(dir.path().join("src")).unwrap();
            fs::write(dir.path().join(source), "").unwrap();
            fs::write(dir.path().join("Cargo.toml"), manifest).unwrap();
            dir
        };
        let package = "[package]\nname = \"demo\"\nversion = \"0.0.2\"\n";
        let cases = [
            ("a library", package.to_owned(), "src/lib.rs", true),
            ("a binary", package.to_owned(), "src/main.rs", false),
            (
                "a proc-macro",
                format!("{package}\n[lib]\nproc-macro = true\n"),
                "src/lib.rs",
                false,
            ),
            (
                "the old proc_macro spelling",
                format!("{package}\n[lib]\nproc_macro = true\n"),
                "src/lib.rs",
                false,
            ),
        ];
        for (label, manifest, source, expected) in cases {
            let dir = crate_with(&manifest, source);
            assert_eq!(
                checkable(&dir.path().join("Cargo.toml")).unwrap(),
                expected,
                "{label}"
            );
        }
    }

    #[test]
    fn a_crate_at_1_0_fails() {
        let error = skip_reason(
            "demo",
            Bump::Patch,
            BreakingMark::None,
            &version("1.0.0"),
            None,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("1.0"), "{error:#}");
    }

    #[test]
    fn the_largest_bump_for_the_package_wins() {
        let fragment = |name: &str, bump: Bump| Fragment {
            path: "f.md".into(),
            packages: vec![PackageBump {
                name: name.into(),
                bump,
                breaking: false,
            }],
            summary: String::new(),
            group: None,
        };
        let fragments = [
            fragment("demo", Bump::Patch),
            fragment("demo", Bump::Minor),
            fragment("other", Bump::Major),
        ];
        assert_eq!(pending_bump(&fragments, "demo"), Bump::Minor);
        assert_eq!(pending_bump(&fragments, "none"), Bump::None);
    }

    #[test]
    fn heuristic_features_matches_cargo_semver_checks_defaults() {
        let selected = heuristic_features([
            "default",
            "input",
            "surface",
            "unstable",
            "unstable-extra",
            "unstable_api",
            "_internal",
            "nightly",
            "bench",
            "no_std",
            "color",
        ]);
        assert_eq!(selected, ["color", "input", "surface"]);
    }

    #[test]
    fn parse_workspace_metadata_reads_lib_targets_features_and_lockfile() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("Cargo.lock"), "version = 4\n").unwrap();
        let ws = dir.path().display();
        let raw = formatdoc! {r#"
            {{
              "workspace_root": "{ws}",
              "target_directory": "{ws}/target",
              "workspace_members": ["pkg-core", "pkg-macro", "pkg-bin"],
              "packages": [
                {{
                  "id": "pkg-core",
                  "name": "pkg-core",
                  "manifest_path": "{ws}/pkg-core/Cargo.toml",
                  "features": {{ "default": ["a"], "a": [], "unstable": [], "_priv": [] }},
                  "targets": [{{ "name": "pkg-core", "kind": ["lib"] }}]
                }},
                {{
                  "id": "pkg-macro",
                  "name": "pkg-macro",
                  "manifest_path": "{ws}/pkg-macro/Cargo.toml",
                  "features": {{}},
                  "targets": [{{ "name": "pkg-macro", "kind": ["proc-macro"] }}]
                }},
                {{
                  "id": "pkg-bin",
                  "name": "pkg-bin",
                  "manifest_path": "{ws}/pkg-bin/Cargo.toml",
                  "features": {{}},
                  "targets": [{{ "name": "pkg-bin", "kind": ["bin"] }}]
                }}
              ]
            }}
        "#};
        let parsed = parse_workspace_metadata(&raw).unwrap();
        assert_eq!(parsed.lockfile, LockfileMode::Locked);
        assert_eq!(parsed.packages.len(), 1);
        let core = parsed.packages.get("pkg-core").unwrap();
        assert_eq!(core.lib_json_stem, "pkg_core");
        assert_eq!(core.features, ["a"]);
    }

    #[test]
    fn locate_baseline_manifest_finds_moved_crate_in_workspace_or_subdir() {
        let current = RepoFixture::new(&[(
            "crates/demo-core/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-core"
            "#},
        )]);
        let workspace_baseline = RepoFixture::new(&[(
            "Cargo.toml",
            indoc! {r#"
                [workspace]
                members = ["demo-core"]
            "#},
        )]);
        let moved = current.path().join("crates/demo-core/Cargo.toml");
        assert_eq!(
            locate_baseline_manifest(
                current.path(),
                &moved,
                workspace_baseline.path(),
                "demo-core"
            )
            .unwrap(),
            workspace_baseline.path().join("Cargo.toml")
        );

        let subdir_baseline = RepoFixture::new(&[
            (
                "Cargo.toml",
                indoc! {r#"
                    [workspace]
                    members = ["other"]
                    exclude = ["legacy/demo-core"]
                "#},
            ),
            (
                "legacy/demo-core/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-core"
                "#},
            ),
        ]);
        assert_eq!(
            locate_baseline_manifest(current.path(), &moved, subdir_baseline.path(), "demo-core")
                .unwrap(),
            subdir_baseline.path().join("legacy/demo-core/Cargo.toml")
        );
    }

    #[test]
    fn cargo_doc_and_diff_argv_build_expected_commands() {
        let info = CrateBuildInfo {
            name: "demo-core".to_owned(),
            manifest_path: PathBuf::from("/w/demo-core/Cargo.toml"),
            lib_json_stem: "demo_core".to_owned(),
            features: vec!["color".to_owned(), "input".to_owned()],
        };
        let doc = cargo_doc_argv(&info, LockfileMode::Locked, Path::new("/w/target/current"));
        assert_eq!(
            doc,
            [
                "cargo",
                "doc",
                "--manifest-path",
                "/w/demo-core/Cargo.toml",
                "--package",
                "demo-core",
                "--lib",
                "--no-deps",
                "--target-dir",
                "/w/target/current",
                "--locked",
                "--features",
                "color,input",
            ]
        );
        let diff = diff_argv(
            Path::new("/w/target/current/doc/demo_core.json"),
            Path::new("/w/target/base/doc/demo_core.json"),
            "demo-core",
        );
        assert_eq!(
            diff,
            [
                "cargo",
                "semver-checks",
                "--current-rustdoc",
                "/w/target/current/doc/demo_core.json",
                "--baseline-rustdoc",
                "/w/target/base/doc/demo_core.json",
                "--package",
                "demo-core",
                "--release-type",
                "minor",
            ]
        );
    }

    #[test]
    fn rustdoc_env_preserves_plain_and_encoded_flags() {
        let plain = rustdoc_env(|key| match key {
            "RUSTFLAGS" => Some("-C target-cpu=native".to_owned()),
            _ => None,
        });
        assert_eq!(plain[0], ("RUSTC_BOOTSTRAP".to_owned(), "1".to_owned()));
        assert_eq!(
            plain[1],
            (
                "RUSTFLAGS".to_owned(),
                "-C target-cpu=native --cap-lints=warn -Awarnings".to_owned()
            )
        );
        assert_eq!(plain[2].0, "RUSTDOCFLAGS");
        assert!(
            plain[2].1.contains("--output-format=json"),
            "{}",
            plain[2].1
        );

        let encoded = rustdoc_env(|key| match key {
            "CARGO_ENCODED_RUSTDOCFLAGS" => Some("--cfg\x1fdocsrs".to_owned()),
            _ => None,
        });
        assert_eq!(encoded[2].0, "CARGO_ENCODED_RUSTDOCFLAGS");
        assert!(
            encoded[2]
                .1
                .starts_with("--cfg\x1fdocsrs\x1f-Z\x1funstable-options"),
            "{}",
            encoded[2].1
        );

        let empty_encoded = rustdoc_env(|key| match key {
            "CARGO_ENCODED_RUSTDOCFLAGS" => Some(String::new()),
            _ => None,
        });
        assert_eq!(empty_encoded[2].0, "CARGO_ENCODED_RUSTDOCFLAGS");
        assert!(
            empty_encoded[2].1.starts_with("-Z\x1funstable-options"),
            "{}",
            empty_encoded[2].1
        );
    }

    #[test]
    fn parse_build_target_json_handles_string_array_and_empty() {
        assert_eq!(
            parse_build_target_json(r#""aarch64-apple-darwin""#).as_deref(),
            Some("aarch64-apple-darwin")
        );
        assert_eq!(
            parse_build_target_json(r#"["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]"#)
                .as_deref(),
            Some("x86_64-unknown-linux-gnu")
        );
        assert_eq!(parse_build_target_json("null"), None);
        assert_eq!(parse_build_target_json("[]"), None);
    }

    #[test]
    fn rustdoc_json_path_and_sanitize_tag_handle_targets_and_slashes() {
        assert_eq!(
            rustdoc_json_path(Path::new("/t"), None, "verctl_core"),
            PathBuf::from("/t/doc/verctl_core.json")
        );
        assert_eq!(
            rustdoc_json_path(
                Path::new("/t"),
                Some("x86_64-unknown-linux-gnu"),
                "verctl_core"
            ),
            PathBuf::from("/t/x86_64-unknown-linux-gnu/doc/verctl_core.json")
        );
        assert_eq!(sanitize_tag("release/v0.9.0"), "release-v0.9.0");
    }

    fn manifest(dir: &TempDir, body: &str) -> PathBuf {
        let path = dir.path().join("Cargo.toml");
        fs::write(&path, body).unwrap();
        path
    }

    const PLAIN: &str = indoc! {r#"
        [package]
        name = "demo"
        version = "0.4.6"
    "#};

    #[test]
    fn a_library_found_by_auto_discovery() {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "").unwrap();
        assert!(has_library(&manifest(&dir, PLAIN)).unwrap());
    }

    #[test]
    fn a_binary_only_crate() {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        assert!(!has_library(&manifest(&dir, PLAIN)).unwrap());
    }

    #[test]
    fn an_explicit_lib_table_or_autolib_off() {
        let dir = TempDir::new().unwrap();
        let explicit = manifest(
            &dir,
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.4.6"

                [lib]
                path = "lib/demo.rs"
            "#},
        );
        assert!(has_library(&explicit).unwrap());
        let off = TempDir::new().unwrap();
        fs::create_dir_all(off.path().join("src")).unwrap();
        fs::write(off.path().join("src/lib.rs"), "").unwrap();
        let path = manifest(
            &off,
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.4.6"
                autolib = false
            "#},
        );
        assert!(!has_library(&path).unwrap());
    }

    #[test]
    fn locked_rustdoc_runner_passes_additive_and_catches_break_against_tag() {
        let repo = RepoFixture::new(&[
            (
                "Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-semver"
                    version = "0.1.0"
                    edition = "2024"
                "#},
            ),
            (
                "Cargo.lock",
                indoc! {r#"
                    version = 4

                    [[package]]
                    name = "demo-semver"
                    version = "0.1.0"
                "#},
            ),
            (
                "src/lib.rs",
                indoc! {"
                    /// Stable API kept at 0.1.0.
                    pub fn keep() -> u32 {
                        1
                    }
                "},
            ),
        ]);
        repo.commit_tag("v0.1.0");

        let config = Config::parse(indoc! {"
            packages:
              - name: demo-semver
                path: Cargo.toml
        "})
        .unwrap();
        let target = Target {
            line: Row {
                name: "demo-semver".to_owned(),
                package: "demo-semver".to_owned(),
                version: "0.1.0".to_owned(),
                baseline: Some("0.1.0".to_owned()),
                decision: Decision::Passed,
            },
            manifest: repo.path().join("Cargo.toml"),
            check: true,
        };
        let mut runner = SemverRunner {
            config: &config,
            root: repo.path(),
            fetch: FetchDefault::Origin,
            current_workspaces: Vec::new(),
            baselines: BTreeMap::new(),
        };

        repo.write_all(&[(
            "src/lib.rs",
            indoc! {"
                /// Stable API kept at 0.1.0.
                pub fn keep() -> u32 {
                    1
                }

                /// Additive API allowed in a patch.
                pub fn extra() -> u32 {
                    2
                }
            "},
        )]);
        runner
            .check_target(&target)
            .expect("additive change should pass locked semver check");

        repo.write_all(&[(
            "src/lib.rs",
            indoc! {"
                /// Breaking change: `keep` was removed.
                pub fn extra() -> u32 {
                    2
                }
            "},
        )]);
        let err = runner
            .check_target(&target)
            .expect_err("removed pub fn should fail locked semver check");
        assert_ne!(err, "");
    }
}
