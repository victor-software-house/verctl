//! HEAD declared-assets resolution for `pending`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use verctl_core::bump;
use verctl_core::config::{Config, MacosSigning};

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
    for target in plan.matrix.include {
        let matched: Vec<String> = plan
            .outputs_of(&target.id)
            .iter()
            .filter(|name| named(name))
            .cloned()
            .collect();
        if !matched.is_empty() {
            outputs.insert(target.id.clone(), matched);
            targets.push(target);
        }
    }
    Ok(HeadAssets {
        targets,
        external,
        macos_signing,
        outputs,
        bundle,
        tag: plan.tag,
    })
}
