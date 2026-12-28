use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result};
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use verctl_core::config::Assets;
use verctl_core::publisher_spec::RELEASE_ONLY;

use super::state::target_outputs;
use crate::assets::MatrixTarget;
use crate::forge;

#[cfg(test)]
pub(super) fn checked_targets(
    targets: &[MatrixTarget],
    assets: &[String],
    declared: impl FnOnce() -> Result<Option<Vec<String>>>,
) -> Result<Vec<MatrixTarget>> {
    checked_targets_with(targets, &BTreeMap::new(), assets, declared)
}

/// The asset targets a release is checked for. HEAD declares `targets`, and
/// the release is checked only for those its release commit declared too. A
/// target added after the release never reopens it.
///
/// A release that already contains every target's asset is checked for them
/// all. `declared` is then never called, so its old config never has to parse.
/// Otherwise `declared` gives the target ids the release commit's config
/// declared, and `None` for a commit with no config, which is checked for no
/// asset.
pub(super) fn checked_targets_with(
    targets: &[MatrixTarget],
    outputs: &BTreeMap<String, Vec<String>>,
    assets: &[String],
    declared: impl FnOnce() -> Result<Option<Vec<String>>>,
) -> Result<Vec<MatrixTarget>> {
    if targets.iter().all(|target| {
        target_outputs(target, outputs)
            .iter()
            .all(|name| assets.contains(name))
    }) {
        return Ok(targets.to_vec());
    }
    let ids = declared()?.unwrap_or_default();
    Ok(targets
        .iter()
        .filter(|target| ids.contains(&target.id))
        .cloned()
        .collect())
}

/// The bundle a release is checked for: HEAD declares `bundle`, and the
/// release is checked for it when it already contains it, or when its version
/// commit set `packslip` too, which `declared` reads. A release that shipped
/// before `packslip` stays complete.
pub(super) fn checked_bundle<'a>(
    bundle: Option<&'a str>,
    assets: &[String],
    declared: impl FnOnce() -> Result<bool>,
) -> Result<Option<&'a str>> {
    let Some(name) = bundle else {
        return Ok(None);
    };
    if assets.iter().any(|existing| existing == name) || declared()? {
        return Ok(Some(name));
    }
    Ok(None)
}

/// The asset target ids the config at `path` declared at commit `sha`, or
/// `None` when that commit has no file there. `path` is the config this run
/// loaded, so a nested or renamed config is read where it lives.
pub(super) fn declared_at(root: &Path, path: &Path, sha: &str) -> Result<Option<Vec<String>>> {
    Ok(declared_config_at(root, path, sha)?
        .map(|declared| declared.assets.map_or_default(|assets| assets.0)))
}

/// Whether the config at `path` set `packslip` at commit `sha`, and `false`
/// when that commit has no file there. A Release is checked for the bundle
/// only if its version commit declared it, so adding `packslip` later never
/// reopens a Release that shipped without one.
pub(super) fn packslip_declared_at(root: &Path, path: &Path, sha: &str) -> Result<bool> {
    Ok(declared_config_at(root, path, sha)?.is_some_and(|declared| declared.packslip.is_some()))
}

/// Whether `package_name` had registry publishing enabled in the config at
/// `path` at commit `sha`.
///
/// Returns `true` when `sha` has no config file (preserving pre-verctl
/// releases), and `false` when the config at `sha` omits `package_name`, sets
/// `publisher = "none"`, or marks it `marker = true`.
pub(super) fn package_published_at(
    root: &Path,
    path: &Path,
    sha: &str,
    package_name: &str,
) -> Result<bool> {
    let Some(declared) = declared_config_at(root, path, sha)? else {
        return Ok(true);
    };
    Ok(declared
        .packages
        .iter()
        .find(|pkg| pkg.name == package_name)
        .is_some_and(|pkg| !pkg.marker && pkg.publisher.as_deref() != Some(RELEASE_ONLY)))
}

fn declared_config_at(root: &Path, path: &Path, sha: &str) -> Result<Option<DeclaredTargets>> {
    let path = path
        .canonicalize()
        .with_context(|| format!("resolve {}", path.display()))?;
    let Some((found, input)) = forge::config_input_at(root, &path, sha)? else {
        return Ok(None);
    };
    let declared: DeclaredTargets = input
        .parse()
        .with_context(|| format!("the asset targets of {} at commit {sha}", found.display()))?;
    Ok(Some(declared))
}

/// One `[[packages]]` entry read from an old revision of the config, carrying
/// only the fields that decide whether that revision uploaded to a registry.
#[derive(Deserialize)]
pub(super) struct DeclaredPackage {
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) publisher: Option<String>,
    #[serde(default)]
    pub(super) marker: bool,
}

/// The asset target ids and release-only package flags an old revision of the
/// config contains, and nothing else. It is read without the current schema: a
/// key that a later verctl renamed or removed must not stop an old release
/// from being judged. Unknown keys are ignored here and only here.
#[derive(Deserialize)]
pub(super) struct DeclaredTargets {
    /// `assets`, when the revision declares any.
    #[serde(default)]
    pub(super) assets: Option<TargetIds>,
    /// `packslip`, when the revision sets it. Its value is not read.
    #[serde(default)]
    pub(super) packslip: Option<IgnoredAny>,
    /// `packages`, carrying only the fields needed to tell whether a package
    /// published to a registry at that revision.
    #[serde(default)]
    pub(super) packages: Vec<DeclaredPackage>,
}

/// The `assets` mapping of an old config, reduced to its target ids, in file
/// order. A target sits directly under `assets`, beside the settings
/// ([`Assets::SETTINGS`]), so every key that is not a setting is a
/// target. The fields of a target are not read.
pub(super) struct TargetIds(pub(super) Vec<String>);

impl<'de> Deserialize<'de> for TargetIds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let keys = mapping_keys(deserializer)?;
        Ok(Self(
            keys.into_iter()
                .filter(|key| !Assets::is_setting(key.as_str()))
                .collect(),
        ))
    }
}

/// The keys of a mapping, each value skipped unread.
fn mapping_keys<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    struct Keys;
    impl<'de> Visitor<'de> for Keys {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a mapping of asset targets")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut keys = Vec::new();
            while let Some(key) = map.next_key::<String>()? {
                map.next_value::<IgnoredAny>()?;
                keys.push(key);
            }
            Ok(keys)
        }
    }
    deserializer.deserialize_map(Keys)
}
