use std::{collections::BTreeSet, path::Path};

use anyhow::{Context, Result};
use glob::{MatchOptions, Pattern};
use toml_edit::{Array, DocumentMut, Item};
use verctl_git as git;

/// Every publishable Cargo `[package].name` that belonged to `spec_manifest`
/// at commit `sha`: the root `[package].name` when present, plus every member
/// matching `[workspace].members` minus `[workspace].exclude` (skipping
/// `publish = false` / `publish = []`).
///
/// Matching by crate name rather than current path handles single-crate to
/// workspace refactors and crates moved to another directory since `sha`. A
/// crate whose `[package].name` changed after `sha` is treated as a separate
/// package on crates.io and therefore counts as absent at `sha`.
pub(crate) fn cargo_packages_at(
    root: &Path,
    sha: &str,
    spec_manifest: &Path,
) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let root_canon = root
        .canonicalize()
        .with_context(|| format!("resolve {}", root.display()))?;
    let canonical = spec_manifest
        .canonicalize()
        .with_context(|| format!("resolve {}", spec_manifest.display()))?;
    let Some(root_raw) = git::file_at(&root_canon, sha, &canonical)? else {
        return Ok(names);
    };
    let root_doc = root_raw
        .parse::<DocumentMut>()
        .with_context(|| format!("{} at commit {sha}", canonical.display()))?;
    if let Some(name) = publishable_package_name(&root_doc) {
        names.insert(name);
    }
    if let Some(workspace) = root_doc.get("workspace").and_then(Item::as_table_like) {
        let members = workspace_globs(workspace.get("members"))?;
        if !members.is_empty() {
            let exclude = workspace_globs(workspace.get("exclude"))?;
            let spec_dir = canonical.parent().unwrap_or(&root_canon);
            let opts = MatchOptions {
                require_literal_separator: true,
                ..MatchOptions::new()
            };
            for (rel, raw) in git::files_named_at(&root_canon, sha, spec_dir, "Cargo.toml")? {
                let Some(member_dir) = Path::new(&rel).parent() else {
                    continue;
                };
                if member_dir.as_os_str().is_empty() {
                    continue;
                }
                let member_str = member_dir.to_string_lossy();
                if !members
                    .iter()
                    .any(|pat| pat.matches_with(&member_str, opts))
                    || exclude.iter().any(|pat| {
                        pat.matches_with(&member_str, opts) || member_dir.starts_with(pat.as_str())
                    })
                {
                    continue;
                }
                if let Ok(document) = raw.parse::<DocumentMut>()
                    && let Some(name) = publishable_package_name(&document)
                {
                    names.insert(name);
                }
            }
        }
    }
    Ok(names)
}

pub(crate) fn publishable_package_name(document: &DocumentMut) -> Option<String> {
    let package = document.get("package")?.as_table_like()?;
    if package.get("publish").is_some_and(|publish| {
        publish.as_bool() == Some(false) || publish.as_array().is_some_and(Array::is_empty)
    }) {
        return None;
    }
    package
        .get("name")
        .and_then(Item::as_str)
        .map(str::to_owned)
}

fn workspace_globs(item: Option<&Item>) -> Result<Vec<Pattern>> {
    let Some(array) = item.and_then(Item::as_array) else {
        return Ok(Vec::new());
    };
    let mut patterns = Vec::with_capacity(array.len());
    for value in array {
        if let Some(raw) = value.as_str() {
            let trimmed = raw.trim_start_matches("./").trim_end_matches('/');
            patterns
                .push(Pattern::new(trimmed).with_context(|| format!("workspace glob `{raw}`"))?);
        }
    }
    Ok(patterns)
}
