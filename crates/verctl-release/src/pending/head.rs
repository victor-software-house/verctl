//! HEAD declared-assets resolution for `pending`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result};
use verctl_core::bump;
use verctl_core::config::{Config, MacosSigning};
use verctl_git as git;

use super::Assets;
use crate::assets::{self, MatrixTarget};

/// What HEAD's config declares for the Release that carries the assets.
pub(super) struct HeadAssets {
    /// The targets whose assets the Release is checked for.
    pub(super) targets: Vec<MatrixTarget>,
    /// Target ids built externally outside `verctl release asset`.
    pub(super) external: BTreeSet<String>,
    /// macOS signing mode per target id.
    pub(super) macos_signing: BTreeMap<String, MacosSigning>,
    /// All resolved uploaded asset file names per target id.
    pub(super) outputs: BTreeMap<String, Vec<String>>,
    /// Relative config root prefix for anchored workflow asset paths, or `None`
    /// when assets stage directly at the checkout root.
    pub(super) root_prefix: Option<String>,
    /// The packslip bundle, when HEAD sets `packslip`.
    pub(super) bundle: Option<&'static str>,
    /// The tag of that Release.
    pub(super) tag: String,
}

/// The assets HEAD declares, with none when `assets` is [`Assets::Skip`] or
/// the config has no `assets`. A non-empty `declared_assets` keeps only the
/// files it names.
pub(super) fn resolve(
    config: &Config,
    root: &Path,
    assets: Assets,
    declared_assets: &[String],
) -> Result<HeadAssets> {
    if matches!(assets, Assets::Skip) || config.assets.is_none() {
        return Ok(HeadAssets {
            targets: Vec::new(),
            external: BTreeSet::new(),
            macos_signing: BTreeMap::new(),
            outputs: BTreeMap::new(),
            root_prefix: None,
            bundle: None,
            tag: String::new(),
        });
    }
    let plan = assets::plan(config, root)?;
    if bump::unreleased(&plan.version) {
        return Ok(HeadAssets {
            targets: Vec::new(),
            external: BTreeSet::new(),
            macos_signing: BTreeMap::new(),
            outputs: BTreeMap::new(),
            root_prefix: None,
            bundle: None,
            tag: String::new(),
        });
    }
    let named =
        |name: &str| declared_assets.is_empty() || declared_assets.iter().any(|d| d == name);
    let bundle = plan
        .packslip
        .is_some()
        .then_some(assets::BUNDLE)
        .filter(|name| named(name));
    let external: BTreeSet<String> = plan
        .matrix
        .include
        .iter()
        .filter(|target| plan.is_external(&target.id))
        .map(|target| target.id.clone())
        .collect();
    let macos_signing: BTreeMap<String, MacosSigning> = plan
        .matrix
        .include
        .iter()
        .map(|target| (target.id.clone(), plan.macos_signing_of(&target.id)))
        .collect();
    let mut outputs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut targets = Vec::new();
    for target in &plan.matrix.include {
        let matched: Vec<String> = plan
            .outputs_of(&target.id)
            .iter()
            .filter(|name| named(name))
            .cloned()
            .collect();
        if !matched.is_empty() {
            outputs.insert(target.id.clone(), matched);
            targets.push(target.clone());
        }
    }
    let root_prefix = if targets.is_empty() { None } else { staged_prefix(root)? };
    Ok(HeadAssets {
        targets,
        external,
        macos_signing,
        outputs,
        root_prefix,
        bundle,
        tag: plan.tag,
    })
}

/// Relative prefix from the checkout root to `root`, or `None` when staged
/// assets land directly at the checkout root. Uses the covering git worktree
/// root first; for non-git checkouts, checks `GITHUB_WORKSPACE` and then the
/// current working directory without failing when neither covers `root`.
fn staged_prefix(root: &Path) -> Result<Option<String>> {
    let abs_root =
        fs::canonicalize(root).with_context(|| format!("resolve asset root {}", root.display()))?;
    if let Some(workdir) = git::workdir_covering(root) {
        let abs_base = fs::canonicalize(&workdir)
            .with_context(|| format!("resolve git worktree {}", workdir.display()))?;
        let relative = abs_root.strip_prefix(&abs_base).with_context(|| {
            format!(
                "asset root {} is outside git worktree {}",
                abs_root.display(),
                abs_base.display()
            )
        })?;
        let text = relative
            .to_str()
            .with_context(|| format!("asset root {} is not valid UTF-8", relative.display()))?
            .trim_matches('/');
        return Ok((!text.is_empty()).then(|| text.to_owned()));
    }
    let candidates = [
        env::var_os("GITHUB_WORKSPACE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        env::current_dir().ok(),
    ];
    for candidate in candidates.into_iter().flatten() {
        let Ok(abs_base) = fs::canonicalize(&candidate) else {
            continue;
        };
        if let Ok(relative) = abs_root.strip_prefix(&abs_base) {
            let text = relative
                .to_str()
                .with_context(|| format!("asset root {} is not valid UTF-8", relative.display()))?
                .trim_matches('/');
            return Ok((!text.is_empty()).then(|| text.to_owned()));
        }
    }
    Ok(None)
}
