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
use cargo_config2::{Config as CargoConfig, Flags, ResolveOptions};
use semver::Version;
use serde::Serialize;
use tempfile::TempDir;
use toml_edit::{DocumentMut, Item};
use verctl_core::config::Config;
use verctl_core::fragment::{Bump, Fragment};
use verctl_core::members::{self, WorkspaceMetadata as CargoWorkspace};
use verctl_core::process;
use verctl_git::{self as git, FetchDefault};
use verctl_registry::{self as registry, Check};

use crate::{publish, publisher, release};

/// How long one rustdoc build or semver diff may run.
pub const CHECK_TIMEOUT: Duration = Duration::from_mins(30);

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
    packages: BTreeMap<String, CrateBuildSpec>,
}

/// What `cargo doc` needs to generate rustdoc JSON for one library crate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CrateBuildSpec {
    name: String,
    manifest_path: PathBuf,
    lib_json_stem: String,
    features: Vec<String>,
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
) -> Result<(PathBuf, LockfileMode, CrateBuildSpec)> {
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
    let cargo_ws = members::workspace_metadata(manifest)?;
    Ok(workspace_from_cargo(cargo_ws))
}

fn workspace_from_cargo(metadata: CargoWorkspace) -> WorkspaceMetadata {
    let lockfile = if metadata.workspace_root.join("Cargo.lock").is_file() {
        LockfileMode::Locked
    } else {
        LockfileMode::Unlocked
    };
    let mut packages = BTreeMap::new();
    for pkg in metadata.packages {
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
            CrateBuildSpec {
                name: pkg.name,
                manifest_path: pkg.manifest_path,
                lib_json_stem: lib_target.name.replace('-', "_"),
                features,
            },
        );
    }
    WorkspaceMetadata {
        workspace_root: metadata.workspace_root,
        target_directory: metadata.target_directory,
        lockfile,
        packages,
    }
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

/// Resolved Cargo configuration for one `cargo doc` rustdoc JSON build.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RustdocBuildConfig {
    build_target: Option<String>,
    encoded_rustflags: String,
    encoded_rustdocflags: String,
}

fn resolve_rustdoc_build(cwd: &Path, options: ResolveOptions) -> Result<RustdocBuildConfig> {
    let cfg = CargoConfig::load_with_options(cwd, options)
        .with_context(|| format!("load Cargo config from {}", cwd.display()))?;
    let build_target = cfg
        .build
        .target
        .as_ref()
        .and_then(|targets| targets.first())
        .map(|target| target.triple().to_owned());
    let active_target = build_target.clone().map_or_else(
        || {
            cfg.host_triple()
                .context("resolve Cargo host triple")
                .map(str::to_owned)
        },
        Ok,
    )?;
    let mut rustflags = cfg
        .rustflags(&active_target)
        .context("resolve rustflags from Cargo config")?
        .unwrap_or_else(|| Flags::from(Vec::new()));
    for flag in EXTRA_RUSTFLAGS {
        rustflags.push(*flag);
    }
    let mut rustdocflags = cfg
        .rustdocflags(&active_target)
        .context("resolve rustdocflags from Cargo config")?
        .unwrap_or_else(|| Flags::from(Vec::new()));
    for flag in EXTRA_RUSTDOCFLAGS {
        rustdocflags.push(*flag);
    }
    Ok(RustdocBuildConfig {
        build_target,
        encoded_rustflags: rustflags
            .encode()
            .context("encode CARGO_ENCODED_RUSTFLAGS")?,
        encoded_rustdocflags: rustdocflags
            .encode()
            .context("encode CARGO_ENCODED_RUSTDOCFLAGS")?,
    })
}

fn build_rustdoc_json(
    info: &CrateBuildSpec,
    lockfile: LockfileMode,
    target_dir: &Path,
) -> Result<PathBuf> {
    let argv = cargo_doc_argv(info, lockfile, target_dir);
    let cwd = env::current_dir().context("read current working directory")?;
    let build_cfg = resolve_rustdoc_build(&cwd, ResolveOptions::default())?;
    let env_vars = [
        ("RUSTC_BOOTSTRAP", "1"),
        (
            "CARGO_ENCODED_RUSTFLAGS",
            build_cfg.encoded_rustflags.as_str(),
        ),
        (
            "CARGO_ENCODED_RUSTDOCFLAGS",
            build_cfg.encoded_rustdocflags.as_str(),
        ),
    ];
    process::run_inherit_env(&argv, &env_vars, CHECK_TIMEOUT)
        .with_context(|| format!("build rustdoc JSON for {}", info.name))?;
    let json_path = rustdoc_json_path(
        target_dir,
        build_cfg.build_target.as_deref(),
        &info.lib_json_stem,
    );
    ensure!(
        json_path.is_file(),
        "expected rustdoc JSON at {} after building {}",
        json_path.display(),
        info.name
    );
    Ok(json_path)
}

fn cargo_doc_argv(info: &CrateBuildSpec, lockfile: LockfileMode, target_dir: &Path) -> Vec<String> {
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
mod tests;
