//! Glue between `verctl-core`, `verctl-git`, and `verctl-github`.
//!
//! Keeps `verctl-core`, `verctl-git`, and `verctl-github` free of dependencies
//! on each other.

use std::ffi::OsStr;
use std::path::Path;

use anyhow::Result;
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

/// Load `.ctl/ver.yaml` and verify that any configured `packslip.manifest` is
/// tracked by git.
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
