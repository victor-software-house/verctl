//! Infer a lockfile follow-up from the tree. Same signals mise/corepack use.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use glob::Pattern;
use toml_edit::DocumentMut;

use super::lockfile::{Format, Lockfile};

/// The command that owns a manifest's lockfile: what to run, where, and the
/// lockfile it rewrites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    /// The command, such as `cargo update --workspace`.
    pub argv: Vec<String>,
    /// Where it runs: the directory containing the lockfile, or the manifest's
    /// when no lockfile exists yet.
    pub dir: PathBuf,
    /// The lockfile the command rewrites, when the tree has one.
    pub lockfile: Option<PathBuf>,
}

impl Owner {
    /// The argv joined by spaces, as a report and a driver's `after` show it.
    #[must_use]
    pub fn command(&self) -> String {
        self.argv.join(" ")
    }

    fn new(command: &str, dir: &Path, lockfile: Option<PathBuf>) -> Self {
        let dir = lockfile
            .as_deref()
            .and_then(Path::parent)
            .map_or_else(|| dir.to_path_buf(), Path::to_path_buf);
        Self {
            argv: command.split_whitespace().map(str::to_owned).collect(),
            dir,
            lockfile,
        }
    }
}

/// The command that refreshes the lockfile after `manifest`'s version moves,
/// when the tree has one.
#[must_use]
pub fn follow_up(manifest: &Path) -> Option<String> {
    owner(manifest).map(|owner| owner.command())
}

/// The command that owns `manifest`'s lockfile, found by the signals of
/// [`follow_up`].
#[must_use]
pub fn owner(manifest: &Path) -> Option<Owner> {
    let dir = manifest.parent().unwrap_or(manifest);
    let file_name = manifest.file_name()?.to_str()?;
    match file_name {
        "Cargo.toml" => cargo_owner(dir),
        "package.json" => javascript_owner(dir),
        "pyproject.toml" => python_owner(dir),
        _ => None,
    }
}

fn cargo_owner(dir: &Path) -> Option<Owner> {
    // Not `generate-lockfile`: that re-resolves every dependency, so a bump
    // would carry unrelated moves. Only this package's version went stale.
    let lockfile = find(dir, "Cargo.lock")?;
    Some(Owner::new("cargo update --workspace", dir, Some(lockfile)))
}

/// Lockfile owners for Cargo workspaces listed under `[workspace].exclude`
/// whose own `Cargo.lock` records a path dependency on any crate in
/// `moved_names`.
#[must_use]
pub fn excluded_cargo_owners(manifest: &Path, moved_names: &BTreeSet<String>) -> Vec<Owner> {
    if manifest.file_name().and_then(OsStr::to_str) != Some("Cargo.toml") || moved_names.is_empty()
    {
        return Vec::new();
    }
    let dir = manifest.parent().unwrap_or(manifest);
    let canonical_dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let Some((ws_root, exclude)) = cargo_workspace_exclude(&canonical_dir) else {
        return Vec::new();
    };
    if exclude.is_empty() {
        return Vec::new();
    }
    let ceiling = workdir_covering(&ws_root).unwrap_or_else(|| ws_root.clone());
    let mut dirs = BTreeSet::new();
    for pattern in &exclude {
        for candidate in expand_exclude_pattern(&ws_root, pattern) {
            let Ok(canonical) = candidate.canonicalize() else {
                continue;
            };
            if canonical == ws_root || !canonical.starts_with(&ceiling) {
                continue;
            }
            if canonical.join("Cargo.toml").is_file() && canonical.join("Cargo.lock").is_file() {
                dirs.insert(canonical);
            }
        }
    }
    dirs.into_iter()
        .filter_map(|excluded_dir| {
            let lock_path = excluded_dir.join("Cargo.lock");
            let text = fs::read_to_string(&lock_path).ok()?;
            let lock = Lockfile::parse(Format::Cargo, &text).ok()?;
            lock.members()
                .any(|entry| moved_names.contains(&entry.name))
                .then(|| Owner::new("cargo update --workspace", &excluded_dir, Some(lock_path)))
        })
        .collect()
}

fn cargo_workspace_exclude(canonical_dir: &Path) -> Option<(PathBuf, Vec<String>)> {
    for ancestor in scope(canonical_dir) {
        let candidate = ancestor.join("Cargo.toml");
        if !candidate.is_file() {
            continue;
        }
        let Some(exclude) = read_workspace_exclude(&candidate) else {
            continue;
        };
        if ancestor != canonical_dir && is_excluded_dir(&ancestor, &exclude, canonical_dir) {
            return None;
        }
        return Some((ancestor, exclude));
    }
    None
}

fn read_workspace_exclude(manifest: &Path) -> Option<Vec<String>> {
    let raw = fs::read_to_string(manifest).ok()?;
    let document = raw.parse::<DocumentMut>().ok()?;
    let workspace = document.get("workspace")?.as_table_like()?;
    let exclude = workspace
        .get("exclude")
        .and_then(|item| item.as_array())
        .map_or_default(|array| {
            array
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        });
    Some(exclude)
}

fn is_excluded_dir(ws_root: &Path, exclude: &[String], candidate_dir: &Path) -> bool {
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

fn expand_exclude_pattern(ws_root: &Path, pattern: &str) -> Vec<PathBuf> {
    let trimmed = pattern.trim_end_matches('/');
    if trimmed.is_empty() {
        return Vec::new();
    }
    let roots = if trimmed.contains(['*', '?', '[']) {
        let Some(root_str) = ws_root.to_str() else {
            return Vec::new();
        };
        let escaped = format!("{}/{trimmed}", Pattern::escape(root_str));
        let Ok(paths) = glob::glob(&escaped) else {
            return Vec::new();
        };
        paths.flatten().collect()
    } else {
        vec![ws_root.join(trimmed)]
    };
    let mut found = Vec::new();
    for root in roots {
        collect_cargo_dirs(&root, &mut found);
    }
    found
}

fn collect_cargo_dirs(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    if dir.join("Cargo.toml").is_file() && dir.join("Cargo.lock").is_file() {
        out.push(dir.to_path_buf());
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if matches!(name, "target" | "node_modules" | "vendor") || name.starts_with('.') {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_cargo_dirs(&path, out);
        }
    }
}

/// `uv.lock` records the project's own version, so a bump leaves it stale.
/// `uv lock` keeps every locked dependency it can ([uv: upgrading locked
/// package versions]), so only that version moves.
///
/// [uv: upgrading locked package versions]: https://docs.astral.sh/uv/concepts/projects/sync/#upgrading-locked-package-versions
fn python_owner(dir: &Path) -> Option<Owner> {
    let lockfile = find(dir, "uv.lock")?;
    Some(Owner::new("uv lock", dir, Some(lockfile)))
}

/// The lockfiles each JavaScript package manager writes, in the order the
/// tree is searched.
const JAVASCRIPT_LOCKFILES: [(&str, &str); 6] = [
    ("bun", "bun.lock"),
    ("bun", "bun.lockb"),
    ("pnpm", "pnpm-lock.yaml"),
    ("yarn", "yarn.lock"),
    ("npm", "package-lock.json"),
    ("npm", "npm-shrinkwrap.json"),
];

fn javascript_owner(dir: &Path) -> Option<Owner> {
    if let Some(name) = package_manager_field(&dir.join("package.json")) {
        let lockfile = JAVASCRIPT_LOCKFILES
            .iter()
            .filter(|(manager, _)| *manager == name)
            .find_map(|(_, file_name)| find(dir, file_name));
        return Some(Owner::new(&install_command(&name), dir, lockfile));
    }
    for ancestor in scope(dir) {
        for (manager, file_name) in JAVASCRIPT_LOCKFILES {
            let lockfile = ancestor.join(file_name);
            if lockfile.is_file() {
                return Some(Owner::new(&install_command(manager), dir, Some(lockfile)));
            }
        }
    }
    None
}

/// `dir` and every ancestor up to the working tree that contains it.
///
/// The repository root is the ceiling: a lockfile above it belongs to
/// some other project that happens to contain this one on disk. Without
/// a repository the search never leaves `dir` at all, so a lockfile in a
/// parent directory is never matched to this manifest.
fn scope(dir: &Path) -> Vec<PathBuf> {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let ceiling = workdir_covering(&dir);
    let mut dirs = Vec::new();
    for ancestor in dir.ancestors() {
        dirs.push(ancestor.to_path_buf());
        if ceiling.as_deref().is_none_or(|ceiling| ancestor == ceiling) {
            break;
        }
    }
    dirs
}

/// The nearest `file_name` in [`scope`].
fn find(dir: &Path, file_name: &str) -> Option<PathBuf> {
    scope(dir)
        .into_iter()
        .map(|ancestor| ancestor.join(file_name))
        .find(|path| path.is_file())
}

fn package_manager_field(package_json: &Path) -> Option<String> {
    let raw = fs::read_to_string(package_json).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let field = value.get("packageManager")?.as_str()?;
    let name = field.split('@').next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn install_command(manager: &str) -> String {
    match manager {
        "bun" => "bun install".into(),
        "pnpm" => "pnpm install".into(),
        "yarn" => "yarn install".into(),
        other => format!("{other} install"),
    }
}

/// Nearest ancestor of `dir` containing a `.git` entry, canonicalized.
fn workdir_covering(dir: &Path) -> Option<PathBuf> {
    let start = dir.canonicalize().ok()?;
    start
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests;
