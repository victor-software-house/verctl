use std::collections::BTreeMap;
use std::path::Path;
use std::slice;

use anyhow::{Result, bail, ensure};
use verctl_core::config::{Config, NAME_PLACEHOLDER};

use super::{Entry, TagPlan};

/// The tag plans of the packages at `0.0.0` that a run plans.
///
/// [`super::plan`] leaves such a package out of its tags, so a new package
/// beside a released one does not break a shared `v{version}` tag. Each
/// package's tag is rendered over that package alone, so another version never
/// breaks the template. Packages that render one tag share its plan.
///
/// # Errors
///
/// Returns an error when [`tags_for`] rejects a package.
pub(crate) fn zero_tags(
    config: &Config,
    entries: &[&Entry],
    roots: Option<(&Path, &Path)>,
) -> Result<Vec<TagPlan>> {
    let mut plans: Vec<TagPlan> = Vec::new();
    for entry in entries {
        for plan in tags_for_in(config, slice::from_ref(*entry), roots)? {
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
/// A template without `{name}` names one tag per Go submodule prefix (and one
/// shared tag for every other package) and refuses when packages sharing a tag
/// do not share one version. A template with `{name}` names one tag per
/// package and refuses when two packages would render the same tag. A nested
/// `go.mod` package gets its directory prefix (`<dir>/vX.Y.Z`) when the
/// template does not use `{name}` and the rendered tag does not already start
/// with `<dir>/`.
///
/// # Errors
///
/// Returns an error when:
///
/// - `packages` is empty.
/// - Packages sharing a tag without `{name}` have more than one version.
/// - Two tags render the same tag string.
/// - The template cannot be rendered.
pub fn tags_for(config: &Config, packages: &[Entry]) -> Result<Vec<TagPlan>> {
    tags_for_in(config, packages, None)
}

/// Like [`tags_for`], resolving nested Go module directories relative to the
/// repository root when `roots` supplies `(config_root, repo_root)`.
pub(crate) fn tags_for_in(
    config: &Config,
    packages: &[Entry],
    roots: Option<(&Path, &Path)>,
) -> Result<Vec<TagPlan>> {
    ensure!(
        !packages.is_empty(),
        "the config declares no packages to publish"
    );
    if config.tags.uses_name() {
        return per_package_tags(config, packages);
    }
    shared_tags(config, packages, roots)
}

fn go_prefix_for(config: &Config, name: &str, roots: Option<(&Path, &Path)>) -> Option<String> {
    let spec = config.packages.iter().find(|spec| spec.name == name)?;
    roots.map_or_else(
        || spec.go_submodule_prefix(),
        |(config_root, repo_root)| spec.go_submodule_prefix_in(config_root, repo_root),
    )
}

fn shared_tags(
    config: &Config,
    packages: &[Entry],
    roots: Option<(&Path, &Path)>,
) -> Result<Vec<TagPlan>> {
    let mut groups: Vec<(Option<String>, Vec<Entry>)> = Vec::new();
    for entry in packages {
        let prefix = go_prefix_for(config, &entry.name, roots);
        if let Some((_, group)) = groups.iter_mut().find(|(known, _)| *known == prefix) {
            group.push(entry.clone());
        } else {
            groups.push((prefix, vec![entry.clone()]));
        }
    }
    let template = &config.tags.template;
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut plans = Vec::with_capacity(groups.len());
    for (prefix, group) in groups {
        let plan = one_shared_tag(config, &group, prefix.as_deref())?;
        let first_name = plan
            .packages
            .first()
            .map_or_else(String::new, |entry| entry.name.clone());
        if let Some(earlier) = seen.insert(plan.tag.clone(), first_name.clone()) {
            bail!(
                "tags.template {template:?} renders the same tag {:?} for {earlier} and {first_name}",
                plan.tag
            );
        }
        plans.push(plan);
    }
    Ok(plans)
}

fn one_shared_tag(config: &Config, packages: &[Entry], prefix: Option<&str>) -> Result<TagPlan> {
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
    let Some(first) = packages.first() else {
        bail!("cannot plan a shared tag without packages");
    };
    let tag = config
        .tags
        .render_with_prefix(&first.version, None, prefix)?;
    let title = format!("{} {}", first.name, first.version);
    Ok(TagPlan {
        tag,
        title,
        packages: packages.to_vec(),
    })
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
