use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};
use cargo_config2::{Config as CargoConfig, Flags, ResolveOptions};
use tempfile::TempDir;
use toml_edit::DocumentMut;
use verctl_core::members::{self, WorkspaceMetadata as CargoWorkspace};
use verctl_core::process;

use super::CHECK_TIMEOUT;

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

/// Whether a workspace carries a `Cargo.lock` file and should build with
/// `--locked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LockfileMode {
    Locked,
    Unlocked,
}

/// Extracted source tree and shared target directory for one baseline release
/// tag.
pub(super) struct BaselineTree {
    pub(super) _temp: TempDir,
    pub(super) root: PathBuf,
    pub(super) target_dir: PathBuf,
    pub(super) workspaces: Vec<WorkspaceMetadata>,
}

/// Offline `cargo metadata --no-deps` view of one Cargo workspace.
#[derive(Debug, Clone)]
pub(super) struct WorkspaceMetadata {
    pub(super) workspace_root: PathBuf,
    pub(super) target_directory: PathBuf,
    pub(super) lockfile: LockfileMode,
    pub(super) packages: BTreeMap<String, CrateBuildSpec>,
}

/// What `cargo doc` needs to generate rustdoc JSON for one library crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CrateBuildSpec {
    pub(super) name: String,
    pub(super) manifest_path: PathBuf,
    pub(super) lib_json_stem: String,
    pub(super) features: Vec<String>,
}

/// Resolve `crate_name` in the workspace containing `manifest`, reusing any
/// cached offline metadata whose workspace already covers `manifest`.
pub(super) fn resolve_crate(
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
pub(super) fn locate_baseline_manifest(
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

pub(super) fn workspace_from_cargo(metadata: CargoWorkspace) -> WorkspaceMetadata {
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
pub(super) fn heuristic_features<'a>(declared: impl IntoIterator<Item = &'a str>) -> Vec<String> {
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
pub(super) struct RustdocBuildConfig {
    pub(super) build_target: Option<String>,
    pub(super) encoded_rustflags: String,
    pub(super) encoded_rustdocflags: String,
}

pub(super) fn resolve_rustdoc_build(
    cwd: &Path,
    options: ResolveOptions,
) -> Result<RustdocBuildConfig> {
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

pub(super) fn build_rustdoc_json(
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

pub(super) fn cargo_doc_argv(
    info: &CrateBuildSpec,
    lockfile: LockfileMode,
    target_dir: &Path,
) -> Vec<String> {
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

pub(super) fn diff_argv(
    current_json: &Path,
    baseline_json: &Path,
    crate_name: &str,
) -> Vec<String> {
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

pub(super) fn rustdoc_json_path(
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
pub(super) fn sanitize_tag(tag: &str) -> String {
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
pub(super) fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}
