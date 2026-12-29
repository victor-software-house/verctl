//! Read-only brownfield inspection of an existing repository.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use glob::{Pattern, glob};
use serde_json::Value;
use toml_edit::{DocumentMut, Item};
use verctl_core::{config, detect, members, opt_out::opt_out, repo};
use verctl_registry::npm::is_github_packages_registry;

use super::{
    DetectedPackage, ExistingFiles, MiseState, PACKSLIP_TOOL_KEY, PackageEcosystem, RepoInspection,
    VERCTL_TOOL_KEY, WorkflowState, WorkspacePin,
};
use crate::forge;

/// Inspect the repository containing `start_dir` without modifying any files.
///
/// Resolves the covering git repository root when `start_dir` lies inside a git
/// working tree, falling back to canonicalized `start_dir` otherwise.
///
/// # Errors
///
/// Returns an error when `start_dir` cannot be accessed or when a root manifest
/// cannot be read or parsed.
pub fn inspect(start_dir: &Path) -> Result<RepoInspection> {
    let canonical_start = start_dir
        .canonicalize()
        .with_context(|| format!("resolve directory {}", start_dir.display()))?;
    let (root, is_git_repo) = verctl_git::workdir_covering(&canonical_start)
        .map_or((canonical_start, false), |workdir| (workdir, true));
    let remote = verctl_git::origin_url(&root)
        .ok()
        .and_then(|url| repo::parse_remote(&url).ok())
        .or_else(|| forge::repo(&root).ok());
    let default_branch = verctl_git::upstream_default_branch(&root)
        .or_else(|| verctl_git::current_branch(&root))
        .unwrap_or_else(|| "main".to_owned());

    let mut notices = Vec::new();
    let mut packages = Vec::new();
    collect_cargo_packages(&root, &mut packages, &mut notices);
    collect_js_packages(&root, &mut packages, &mut notices);
    collect_python_packages(&root, &mut packages, &mut notices);
    collect_go_packages(&root, &mut packages, &mut notices);
    if packages.is_empty() {
        collect_version_file(&root, &mut packages);
    }

    let existing = inspect_existing_files(&root, &mut notices);
    if !is_git_repo {
        notices.push(
            "directory is not a git repository; initialize git before running `ver bump --pr` or `ver release`".to_owned(),
        );
    }

    Ok(RepoInspection {
        root,
        is_git_repo,
        remote,
        default_branch,
        packages,
        existing,
        notices,
    })
}

fn load_cargo_manifest(
    manifest_path: &Path,
    notices: &mut Vec<String>,
) -> Option<(DocumentMut, members::WorkspaceMetadata)> {
    let loaded = fs::read_to_string(manifest_path)
        .ok()
        .ok_or_else(|| "could not read Cargo.toml".to_owned())
        .and_then(|raw| {
            raw.parse::<DocumentMut>()
                .ok()
                .ok_or_else(|| "could not parse Cargo.toml as TOML".to_owned())
        })
        .and_then(|doc| {
            members::workspace_metadata(manifest_path)
                .map(|meta| (doc, meta))
                .map_err(|error| format!("skipped Cargo.toml workspace discovery: {error:#}"))
        });
    match loaded {
        Ok(parsed) => Some(parsed),
        Err(notice) => {
            notices.push(notice);
            None
        }
    }
}

fn collect_cargo_packages(root: &Path, out: &mut Vec<DetectedPackage>, notices: &mut Vec<String>) {
    let manifest_path = root.join("Cargo.toml");
    let Some((doc, metadata)) = manifest_path
        .is_file()
        .then(|| load_cargo_manifest(&manifest_path, notices))
        .flatten()
    else {
        return;
    };
    let owner = detect::owner(&manifest_path);
    let lockfile_command = owner.as_ref().map(|item| item.argv.clone());
    let lockfile_path = owner
        .as_ref()
        .and_then(|item| item.lockfile.as_deref())
        .and_then(|path| rel_posix(root, path));
    let has_workspace_version = doc
        .get("workspace")
        .and_then(|ws| ws.get("package"))
        .and_then(|pkg| pkg.get("version"))
        .and_then(Item::as_str)
        .is_some();

    if doc.contains_key("workspace") && has_workspace_version {
        let binaries = collect_cargo_binaries(&metadata.packages);
        let workspace_members = metadata
            .packages
            .iter()
            .map(|pkg| pkg.name.clone())
            .collect::<Vec<_>>();
        let name = choose_workspace_name(root, &doc, &metadata.packages);
        let version = doc
            .get("workspace")
            .and_then(|ws| ws.get("package"))
            .and_then(|pkg| pkg.get("version"))
            .and_then(Item::as_str)
            .map(str::to_owned);
        let all_opt_out = !metadata.packages.is_empty()
            && metadata
                .packages
                .iter()
                .all(|pkg| opt_out(&pkg.manifest_path, root).ok().flatten().is_some());
        let internal_pins = detect_workspace_internal_pins(&doc);
        out.push(DetectedPackage {
            name,
            path: "Cargo.toml".to_owned(),
            version,
            ecosystem: PackageEcosystem::Cargo,
            inferred_publisher: if all_opt_out { "none" } else { "cargo" }.to_owned(),
            inferred_registry: None,
            binaries,
            lockfile_command,
            lockfile_path,
            workspace_members,
            internal_pins,
        });
    } else {
        for pkg in &metadata.packages {
            let rel =
                rel_posix(root, &pkg.manifest_path).unwrap_or_else(|| "Cargo.toml".to_owned());
            let opts_out = opt_out(&pkg.manifest_path, root).ok().flatten().is_some();
            let binaries = pkg
                .targets
                .iter()
                .filter(|target| target.kind.iter().any(|kind| kind == "bin"))
                .map(|target| target.name.clone())
                .collect();
            out.push(DetectedPackage {
                name: pkg.name.clone(),
                path: rel,
                version: (!pkg.version.is_empty()).then(|| pkg.version.clone()),
                ecosystem: PackageEcosystem::Cargo,
                inferred_publisher: if opts_out { "none" } else { "cargo" }.to_owned(),
                inferred_registry: None,
                binaries,
                lockfile_command: lockfile_command.clone(),
                lockfile_path: lockfile_path.clone(),
                workspace_members: Vec::new(),
                internal_pins: Vec::new(),
            });
        }
    }
}

fn collect_cargo_binaries(packages: &[members::WorkspacePackage]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut bins = Vec::new();
    for pkg in packages {
        for target in &pkg.targets {
            if target.kind.iter().any(|kind| kind == "bin") && seen.insert(target.name.clone()) {
                bins.push(target.name.clone());
            }
        }
    }
    bins
}

fn choose_workspace_name(
    root: &Path,
    doc: &DocumentMut,
    packages: &[members::WorkspacePackage],
) -> String {
    doc.get("package")
        .and_then(|pkg| pkg.get("name"))
        .and_then(Item::as_str)
        .map(str::to_owned)
        .or_else(|| {
            root.file_name()
                .and_then(|name| name.to_str())
                .filter(|dir_name| packages.iter().any(|pkg| pkg.name == *dir_name))
                .map(str::to_owned)
        })
        .or_else(|| {
            packages
                .iter()
                .find(|pkg| {
                    pkg.targets
                        .iter()
                        .any(|target| target.kind.iter().any(|kind| kind == "bin"))
                })
                .map(|pkg| pkg.name.clone())
        })
        .or_else(|| packages.first().map(|pkg| pkg.name.clone()))
        .unwrap_or_else(|| dir_fallback_name(root))
}

fn detect_workspace_internal_pins(doc: &DocumentMut) -> Vec<WorkspacePin> {
    let Some(deps) = doc
        .get("workspace")
        .and_then(|ws| ws.get("dependencies"))
        .and_then(Item::as_table_like)
    else {
        return Vec::new();
    };
    let mut pins = Vec::new();
    for (key, item) in deps.iter() {
        let Some(table) = item.as_table_like() else {
            continue;
        };
        let Some(member_path) = table.get("path").and_then(Item::as_str) else {
            continue;
        };
        let Some(version) = table.get("version").and_then(Item::as_str) else {
            continue;
        };
        if version.starts_with('=') {
            pins.push(WorkspacePin {
                crate_name: key.to_owned(),
                member_path: member_path.to_owned(),
            });
        }
    }
    pins
}

fn collect_js_packages(root: &Path, out: &mut Vec<DetectedPackage>, notices: &mut Vec<String>) {
    let patterns = read_js_workspace_globs(root);
    if patterns.is_empty() {
        let root_manifest = root.join("package.json");
        if root_manifest.is_file() {
            match parse_package_json(root, &root_manifest) {
                Some(pkg) => out.push(pkg),
                None => notices.push(
                    "found root package.json without name and version; add packages manually if needed"
                        .to_owned(),
                ),
            }
        }
    } else {
        for manifest in resolve_workspace_manifests(root, &patterns, "package.json") {
            if let Some(pkg) = parse_package_json(root, &manifest) {
                out.push(pkg);
            }
        }
    }
}

fn read_js_workspace_globs(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("pnpm-workspace.yaml"))
        .ok()
        .map(|raw| parse_simple_yaml_list(&raw, "packages"))
        .filter(|globs| !globs.is_empty())
        .unwrap_or_else(|| {
            fs::read_to_string(root.join("package.json"))
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .map_or_else(Vec::new, |value| match value.get("workspaces") {
                    Some(Value::Array(items)) => items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    Some(Value::Object(map)) => map
                        .get("packages")
                        .and_then(Value::as_array)
                        .map_or_else(Vec::new, |items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        }),
                    Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_))
                    | None => Vec::new(),
                })
        })
}

fn parse_simple_yaml_list(raw: &str, key: &str) -> Vec<String> {
    let mut in_section = false;
    let mut items = Vec::new();
    for line in raw.lines() {
        let stripped = line.split('#').next().unwrap_or("").trim();
        if stripped.is_empty() {
            continue;
        }
        if !line.starts_with([' ', '\t']) {
            in_section = stripped == format!("{key}:");
            continue;
        }
        if in_section && let Some(entry) = stripped.strip_prefix('-') {
            let cleaned = entry.trim().trim_matches(['"', '\'']);
            if !cleaned.is_empty() {
                items.push(cleaned.to_owned());
            }
        }
    }
    items
}

fn resolve_workspace_manifests(root: &Path, patterns: &[String], filename: &str) -> Vec<PathBuf> {
    let mut excludes = Vec::new();
    let mut includes = Vec::new();
    for pattern in patterns {
        let trimmed = pattern.trim().trim_end_matches('/');
        if let Some(neg) = trimmed.strip_prefix('!') {
            if let Ok(compiled) = Pattern::new(neg.trim_end_matches('/')) {
                excludes.push(compiled);
            }
        } else if !trimmed.is_empty() {
            includes.push(trimmed.to_owned());
        }
    }
    let Some(root_str) = root.to_str() else {
        return Vec::new();
    };
    let escaped = Pattern::escape(root_str);
    let mut found = BTreeSet::new();
    for pattern in includes {
        let full = format!("{escaped}/{pattern}/{filename}");
        let Ok(paths) = glob(&full) else {
            continue;
        };
        for candidate in paths.flatten() {
            if !candidate.is_file() {
                continue;
            }
            let Ok(rel_dir) = candidate.parent().unwrap_or(&candidate).strip_prefix(root) else {
                continue;
            };
            let rel_text = rel_dir.to_string_lossy().replace('\\', "/");
            if rel_text
                .split('/')
                .any(|seg| matches!(seg, "node_modules" | ".git" | "target"))
            {
                continue;
            }
            if excludes.iter().any(|rule| rule.matches(&rel_text)) {
                continue;
            }
            found.insert(candidate);
        }
    }
    found.into_iter().collect()
}

fn parse_package_json(root: &Path, manifest: &Path) -> Option<DetectedPackage> {
    let raw = fs::read_to_string(manifest).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let name = value.get("name")?.as_str()?.trim();
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|ver| !ver.is_empty())
        .map(str::to_owned);
    if name.is_empty() || version.is_none() {
        return None;
    }
    let is_private = value.get("private").and_then(Value::as_bool) == Some(true);
    let owner = detect::owner(manifest);
    let manager = owner
        .as_ref()
        .and_then(|item| item.argv.first().map(String::as_str))
        .filter(|cmd| matches!(*cmd, "bun" | "pnpm" | "yarn" | "npm"))
        .unwrap_or("npm");
    let inferred_publisher = if is_private { "none" } else { manager }.to_owned();
    let inferred_registry = value
        .get("publishConfig")
        .and_then(|cfg| cfg.get("registry"))
        .and_then(Value::as_str)
        .and_then(|url| is_github_packages_registry(url).then(|| "github".to_owned()));
    let rel = rel_posix(root, manifest)?;
    Some(DetectedPackage {
        name: name.to_owned(),
        path: rel,
        version,
        ecosystem: PackageEcosystem::Npm,
        inferred_publisher,
        inferred_registry,
        binaries: Vec::new(),
        lockfile_command: owner.as_ref().map(|item| item.argv.clone()),
        lockfile_path: owner
            .as_ref()
            .and_then(|item| item.lockfile.as_deref())
            .and_then(|path| rel_posix(root, path)),
        workspace_members: Vec::new(),
        internal_pins: Vec::new(),
    })
}

fn collect_python_packages(root: &Path, out: &mut Vec<DetectedPackage>, notices: &mut Vec<String>) {
    let manifest = root.join("pyproject.toml");
    if !manifest.is_file() {
        return;
    }
    let doc = fs::read_to_string(&manifest)
        .ok()
        .ok_or_else(|| "could not read pyproject.toml".to_owned())
        .and_then(|raw| {
            raw.parse::<DocumentMut>()
                .ok()
                .ok_or_else(|| "could not parse pyproject.toml as TOML".to_owned())
        });
    match doc {
        Err(notice) => notices.push(notice),
        Ok(doc) => {
            if let Some(project) = doc.get("project").and_then(Item::as_table_like)
                && let Some(name) = project.get("name").and_then(Item::as_str)
            {
                let version = project
                    .get("version")
                    .and_then(Item::as_str)
                    .map(str::to_owned);
                if version.is_none() {
                    notices.push(
                        "pyproject.toml omits a static [project].version; verctl requires a static version"
                            .to_owned(),
                    );
                } else {
                    let owner = detect::owner(&manifest);
                    out.push(DetectedPackage {
                        name: name.to_owned(),
                        path: "pyproject.toml".to_owned(),
                        version,
                        ecosystem: PackageEcosystem::Python,
                        inferred_publisher: "none".to_owned(),
                        inferred_registry: None,
                        binaries: Vec::new(),
                        lockfile_command: owner.as_ref().map(|item| item.argv.clone()),
                        lockfile_path: owner
                            .as_ref()
                            .and_then(|item| item.lockfile.as_deref())
                            .and_then(|path| rel_posix(root, path)),
                        workspace_members: Vec::new(),
                        internal_pins: Vec::new(),
                    });
                }
            }
        }
    }
}

fn collect_go_packages(root: &Path, out: &mut Vec<DetectedPackage>, notices: &mut Vec<String>) {
    let manifest = root.join("go.mod");
    if !manifest.is_file() {
        return;
    }
    if let Ok(raw) = fs::read_to_string(&manifest) {
        if let Some((module_path, comment)) = raw
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("module "))
            .map(|line| {
                let rest = line.trim_start_matches("module ").trim();
                rest.split_once("//").map_or((rest, None), |(left, right)| {
                    (left.trim(), Some(right.trim()))
                })
            })
            .filter(|(module_path, _)| !module_path.is_empty())
        {
            let name = module_path
                .rsplit('/')
                .next()
                .unwrap_or(module_path)
                .to_owned();
            let version = comment
                .and_then(|text| text.strip_prefix('v'))
                .filter(|ver| !ver.is_empty())
                .map(str::to_owned);
            if version.is_none() {
                notices.push(
                    "go.mod module line has no trailing `// vX.Y.Z` version comment yet; add one before running `ver bump`".to_owned(),
                );
            }
            out.push(DetectedPackage {
                name,
                path: "go.mod".to_owned(),
                version,
                ecosystem: PackageEcosystem::Go,
                inferred_publisher: "none".to_owned(),
                inferred_registry: None,
                binaries: Vec::new(),
                lockfile_command: None,
                lockfile_path: None,
                workspace_members: Vec::new(),
                internal_pins: Vec::new(),
            });
        }
    } else {
        notices.push("could not read go.mod".to_owned());
    }
}

fn collect_version_file(root: &Path, out: &mut Vec<DetectedPackage>) {
    let version_path = root.join("VERSION");
    if !version_path.is_file() {
        return;
    }
    let version = fs::read_to_string(&version_path)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    out.push(DetectedPackage {
        name: dir_fallback_name(root),
        path: "VERSION".to_owned(),
        version,
        ecosystem: PackageEcosystem::Version,
        inferred_publisher: "none".to_owned(),
        inferred_registry: None,
        binaries: Vec::new(),
        lockfile_command: None,
        lockfile_path: None,
        workspace_members: Vec::new(),
        internal_pins: Vec::new(),
    });
}

fn inspect_existing_files(root: &Path, notices: &mut Vec<String>) -> ExistingFiles {
    let ver_config = match config::discover(root) {
        Ok(found) => found.and_then(|path| rel_posix(root, &path)),
        Err(error) => {
            notices.push(format!("existing .config/ver.* warning: {error:#}"));
            None
        }
    };
    let mise_path = root.join("mise.toml");
    let mise = if mise_path.is_file() {
        let (has_verctl, has_packslip) = fs::read_to_string(&mise_path)
            .ok()
            .and_then(|raw| raw.parse::<DocumentMut>().ok())
            .and_then(|doc| {
                let tools = doc.get("tools")?.as_table_like()?;
                Some((
                    tools.contains_key(VERCTL_TOOL_KEY),
                    tools.contains_key(PACKSLIP_TOOL_KEY),
                ))
            })
            .unwrap_or((false, false));
        MiseState::Present {
            has_verctl,
            has_packslip,
        }
    } else {
        MiseState::Missing
    };

    let workflow_path = root.join(".github/workflows/release.yml");
    let workflow = if workflow_path.is_file() {
        let uses_verctl = fs::read_to_string(&workflow_path).is_ok_and(|text| {
            text.contains("victor-software-house/verctl/.github/workflows/release.yml")
        });
        if uses_verctl { WorkflowState::Verctl } else { WorkflowState::Custom }
    } else {
        WorkflowState::Missing
    };

    let has_packslip_manifest = root.join(".config/packslip.toml").is_file();
    let has_changeset_dir = root.join(".changeset").is_dir();

    let competing_candidates = [
        (".changeset/config.json", "@changesets/cli"),
        ("release-plz.toml", "release-plz"),
        ("knope.toml", "knope"),
        (".knope.toml", "knope"),
        ("dist-workspace.toml", "cargo-dist"),
    ];
    let mut competing_tools = Vec::new();
    for (rel, label) in competing_candidates {
        if root.join(rel).is_file() {
            competing_tools.push(format!("{label} ({rel})"));
            notices.push(format!(
                "detected existing {label} config at {rel}; left untouched"
            ));
        }
    }

    ExistingFiles {
        ver_config,
        mise,
        workflow,
        has_packslip_manifest,
        has_changeset_dir,
        competing_tools,
    }
}

fn dir_fallback_name(root: &Path) -> String {
    root.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("package")
        .to_owned()
}

fn rel_posix(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}
