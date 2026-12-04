//! Glue between `verctl-core`, `verctl-git`, and `verctl-github`.
//!
//! Keeps `verctl-core`, `verctl-git`, and `verctl-github` free of dependencies
//! on each other.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::Result;
use ctl_core::input::{Input, default_formats};
use verctl_core::config::{self, Config};
use verctl_core::graph;
use verctl_core::repo::Repo;

/// Resolve the GitHub repository from `GITHUB_REPOSITORY` or the local git
/// `origin` remote.
///
/// # Errors
///
/// Returns an error when `GITHUB_REPOSITORY` is malformed or `origin` cannot
/// be read or parsed as a GitHub URL.
pub fn repo(root: &Path) -> Result<Repo> {
    verctl_github::repo_with(|| verctl_git::origin_url(root))
}

/// Resolve the target branch of a Version PR from `GITHUB_REF_NAME`,
/// `VERCTL_DEFAULT_BRANCH`, or `origin/HEAD`.
///
/// # Errors
///
/// Returns an error when none of those sources names a branch.
pub fn base_branch(root: &Path) -> Result<String> {
    verctl_github::base_branch_with(verctl_git::configured_default_branch(), || {
        verctl_git::upstream_default_branch(root)
    })
}

/// Load the declarations file at `path` and verify that any configured
/// `packslip.manifest` is tracked by git.
///
/// # Errors
///
/// Returns an error when the file cannot be read, fails schema validation, or
/// names an untracked `packslip.manifest`.
pub fn load_config(path: &Path) -> Result<Config> {
    let config = Config::load(path)?;
    let root = config::root_of(path);
    let needs_tracked = config
        .packslip
        .as_ref()
        .and_then(|packslip| packslip.manifest.as_ref())
        .is_some()
        || config.packages.iter().any(|spec| {
            spec.ecosystem.is_none()
                && !spec.marker
                && spec.path.file_name() == Some(OsStr::new("package.json"))
        });
    if needs_tracked {
        let tracked = verctl_git::tracked(&root)?;
        config.verify_packslip_tracked(&tracked)?;
        graph::verify_ecosystems(&config, &tracked)?;
    }
    graph::validate(&config, &root)?;
    Ok(config)
}

/// Resolve the declarations path under `root`, falling back to
/// `root.join(config::FILE)` when no declarations file exists yet (for
/// synthetic in-memory callers).
///
/// # Errors
///
/// Returns an error if multiple `.config/ver.<ext>` files exist under `root`.
pub(crate) fn default_config_path(root: &Path) -> Result<PathBuf> {
    Ok(config::discover(root)?.unwrap_or_else(|| root.join(config::FILE)))
}

/// Candidate paths to inspect at a historical git revision for `config_path`:
/// `config_path` first, followed by sibling `.config/ver.<ext>` paths and the
/// pre-migration `.ctl/ver.yaml` path when `config_path` is a standard
/// `.config/ver.<ext>` file.
pub(crate) fn config_candidates(config_path: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![config_path.to_path_buf()];
    let Some(dir) = config_path.parent() else {
        return candidates;
    };
    if dir.file_name() == Some(OsStr::new(config::DIR))
        && config_path.file_stem() == Some(OsStr::new(config::STEM))
    {
        let formats = default_formats();
        for name in formats.names() {
            if let Some(format) = formats.get(name) {
                for ext in format.extensions() {
                    let sibling = dir.join(format!("{}.{ext}", config::STEM));
                    if sibling != config_path {
                        candidates.push(sibling);
                    }
                }
            }
        }
        if let Some(repo_root) = dir.parent() {
            candidates.push(repo_root.join(".ctl/ver.yaml"));
        }
    }
    candidates
}

/// Read the declarations file at `rev`, selecting its format from its
/// extension. Checks `config_path` first, then sibling `.config/ver.<ext>`
/// extensions when `config_path` is a standard `.config/ver.<ext>` file.
///
/// # Errors
///
/// Returns an error if git fails to inspect `rev` or the found file's
/// extension is unsupported.
pub(crate) fn config_input_at(
    root: &Path,
    config_path: &Path,
    rev: &str,
) -> Result<Option<(PathBuf, Input)>> {
    for candidate in config_candidates(config_path) {
        if let Some(raw) = verctl_git::file_at(root, rev, &candidate)? {
            let format = default_formats().of(&candidate)?;
            let label = format!("{} at {rev}", candidate.display());
            return Ok(Some((
                candidate,
                Input::new_with_format(label, raw, format),
            )));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use tempfile::tempdir;

    use super::{config_candidates, default_config_path};

    #[test]
    fn config_candidates_includes_siblings_and_legacy_path() {
        let rel = config_candidates(Path::new(".config/ver.toml"));
        assert_eq!(rel.first(), Some(&PathBuf::from(".config/ver.toml")));
        assert!(rel.contains(&PathBuf::from(".config/ver.yaml")));
        assert_eq!(rel.last(), Some(&PathBuf::from(".ctl/ver.yaml")));

        let abs = config_candidates(Path::new("/repo/.config/ver.toml"));
        assert_eq!(abs.first(), Some(&PathBuf::from("/repo/.config/ver.toml")));
        assert!(abs.contains(&PathBuf::from("/repo/.config/ver.yaml")));
        assert_eq!(abs.last(), Some(&PathBuf::from("/repo/.ctl/ver.yaml")));
    }

    #[test]
    fn default_config_path_propagates_duplicate_stem_error() {
        let dir = tempdir().expect("tempdir");
        let cfg = dir.path().join(".config");
        fs::create_dir_all(&cfg).expect("mkdir .config");
        fs::write(cfg.join("ver.toml"), "").expect("write toml");
        fs::write(cfg.join("ver.yaml"), "").expect("write yaml");

        let err = default_config_path(dir.path()).expect_err("duplicate stems must fail");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("ver.toml") && msg.contains("ver.yaml"),
            "{msg}"
        );
    }
}
