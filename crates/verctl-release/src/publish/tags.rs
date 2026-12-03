use std::collections::BTreeMap;
use std::slice;

use anyhow::{Result, bail, ensure};
use verctl_core::config::{Config, NAME_PLACEHOLDER};

use super::{Entry, TagPlan};

/// The tag plans of the standalone packages at `0.0.0` that a run plans.
///
/// [`super::plan`] leaves such a package out of its tags, so a new package
/// beside a released one does not break a shared `v{version}` tag. Each
/// package's tag is rendered over that package alone, so another version never
/// breaks the template. Packages that render one tag share its plan.
///
/// # Errors
///
/// Returns an error when [`tags_for`] rejects a package.
pub(crate) fn zero_tags(config: &Config, entries: &[&Entry]) -> Result<Vec<TagPlan>> {
    let mut plans: Vec<TagPlan> = Vec::new();
    for entry in entries {
        for plan in tags_for(config, slice::from_ref(*entry))? {
            match plans.iter_mut().find(|known| known.tag == plan.tag) {
                Some(known) => known.packages.extend(plan.packages),
                None => plans.push(plan),
            }
        }
    }
    Ok(plans)
}

/// Render `[tags].template` over the packages that will ship.
///
/// A template without `{name}` names one tag for the whole release and refuses
/// when the packages do not share one version. A template with `{name}` names
/// one tag per package and refuses when two packages would render the same tag.
///
/// # Errors
///
/// Returns an error when:
///
/// - `packages` is empty.
/// - A template without `{name}` meets more than one version.
/// - A template with `{name}` renders the same tag for two packages.
/// - The template cannot be rendered.
pub fn tags_for(config: &Config, packages: &[Entry]) -> Result<Vec<TagPlan>> {
    ensure!(
        !packages.is_empty(),
        "the config declares no packages to publish"
    );
    if config.tags.uses_name() {
        return per_package_tags(config, packages);
    }
    one_shared_tag(config, packages)
}

fn one_shared_tag(config: &Config, packages: &[Entry]) -> Result<Vec<TagPlan>> {
    let template = &config.tags.template;
    let mut by_version: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in packages {
        by_version
            .entry(entry.version.as_str())
            .or_default()
            .push(entry);
    }
    if by_version.len() > 1 {
        let detail = packages
            .iter()
            .map(|entry| format!("{}@{}", entry.name, entry.version))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "tags.template {template:?} has no {NAME_PLACEHOLDER}, so it can only name one tag, but this release has more than one version: {detail}"
        );
    }
    let version = packages[0].version.as_str();
    let tag = config.tags.render(version, None)?;
    let title = packages.first().map_or_else(
        || tag.clone(),
        |entry| format!("{} {}", entry.name, entry.version),
    );
    Ok(vec![TagPlan {
        tag,
        title,
        packages: packages.to_vec(),
    }])
}

fn per_package_tags(config: &Config, packages: &[Entry]) -> Result<Vec<TagPlan>> {
    let template = &config.tags.template;
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut tags = Vec::with_capacity(packages.len());
    for entry in packages {
        let tag = config.tags.render(&entry.version, Some(&entry.name))?;
        if let Some(earlier) = seen.insert(tag.clone(), entry.name.clone()) {
            bail!(
                "tags.template {template:?} renders the same tag {tag:?} for {earlier} and {}",
                entry.name
            );
        }
        tags.push(TagPlan {
            tag,
            title: format!("{} {}", entry.name, entry.version),
            packages: vec![entry.clone()],
        });
    }
    Ok(tags)
}
