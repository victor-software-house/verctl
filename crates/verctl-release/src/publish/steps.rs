//! Lifecycle step execution during `verctl release` (`verify`, step-based
//! `publish` environment, and post-finalization `released` steps).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use tempfile::NamedTempFile;
use verctl_core::config::{Config, PackageSpec};

use super::assets::TagRelease;
use super::{Entry, Plan};
use crate::steps::{
    self, StepOutcome, StepPlan, StepPlanPackage, StepRow, StepTarget, WritePolicy,
};

/// Package metadata carried into `verify`, step-based `publish`, and
/// `released` steps for one release run.
pub(super) struct ReleaseStepPlan {
    plan_file: NamedTempFile,
    tags_by_package: BTreeMap<String, String>,
    packages: Vec<ReleaseStepPackage>,
    head: String,
}

pub(super) struct ReleaseStepPackage {
    pub(super) name: String,
    pub(super) version: String,
}

impl ReleaseStepPlan {
    /// Build a temporary `VERCTL_PLAN` JSON file when any `verify`, `released`,
    /// or step-based `publish` hook is configured for this release.
    pub(super) fn create(
        config: &Config,
        selected: &[(&PackageSpec, &Entry)],
        tags: &[TagRelease],
        head: &str,
    ) -> Result<Option<Self>> {
        let needed = !config.at.verify.is_empty()
            || !config.at.released.is_empty()
            || selected.iter().any(|(spec, _)| {
                !spec.at.verify.is_empty()
                    || !spec.at.released.is_empty()
                    || spec.effective_publish_step(config).is_some()
            });
        if !needed {
            return Ok(None);
        }
        let tags_by_package = map_tags_from_releases(tags);
        let plan_packages = selected
            .iter()
            .map(|(spec, entry)| {
                let mut item = StepPlanPackage::new(
                    &entry.name,
                    &entry.version,
                    spec.path.to_string_lossy().replace('\\', "/"),
                );
                item.tag = tags_by_package.get(&entry.name).cloned();
                item.commit = Some(head.to_owned());
                item
            })
            .collect();
        let plan_file = steps::write_plan_file(&StepPlan::new(plan_packages))?;
        let packages = selected
            .iter()
            .map(|(_, entry)| ReleaseStepPackage {
                name: entry.name.clone(),
                version: entry.version.clone(),
            })
            .collect();
        Ok(Some(Self {
            plan_file,
            tags_by_package,
            packages,
            head: head.to_owned(),
        }))
    }

    /// Build a plan for re-checking `released` steps when `pending` is empty
    /// (every package, tag, and Release already exists at HEAD).
    pub(super) fn for_rerun(config: &Config, planned: &Plan, head: &str) -> Result<Option<Self>> {
        let has_released = !config.at.released.is_empty()
            || config
                .packages
                .iter()
                .any(|spec| !spec.at.released.is_empty());
        if !has_released || planned.tags.is_empty() {
            return Ok(None);
        }
        let mut tags_by_package = BTreeMap::new();
        for tag in &planned.tags {
            for pkg in &tag.packages {
                tags_by_package.insert(pkg.name.clone(), tag.tag.clone());
            }
        }
        let plan_packages = planned
            .packages
            .iter()
            .filter_map(|entry| config.find(&entry.name).ok().map(|spec| (spec, entry)))
            .map(|(spec, entry)| {
                let mut item = StepPlanPackage::new(
                    &entry.name,
                    &entry.version,
                    spec.path.to_string_lossy().replace('\\', "/"),
                );
                item.tag = tags_by_package.get(&entry.name).cloned();
                item.commit = Some(head.to_owned());
                item
            })
            .collect();
        let plan_file = steps::write_plan_file(&StepPlan::new(plan_packages))?;
        let packages = planned
            .packages
            .iter()
            .map(|entry| ReleaseStepPackage {
                name: entry.name.clone(),
                version: entry.version.clone(),
            })
            .collect();
        Ok(Some(Self {
            plan_file,
            tags_by_package,
            packages,
            head: head.to_owned(),
        }))
    }

    /// Path of the temporary `VERCTL_PLAN` file.
    pub(super) fn plan_path(&self) -> &Path {
        self.plan_file.path()
    }

    /// Package target metadata for `package` and `version` during step-based
    /// publish or lifecycle step execution.
    pub(super) fn target<'a>(&'a self, package: &'a str, version: &'a str) -> StepTarget<'a> {
        let mut target = StepTarget::new(package, version);
        target.tag = self.tags_by_package.get(package).map(String::as_str);
        target.commit = Some(self.head.as_str());
        target
    }

    /// Run all run-wide and per-package `verify` steps with strict zero-write
    /// enforcement before any release side effect occurs.
    pub(super) fn run_verify(&self, config: &Config, root: &Path) -> Result<Vec<StepRow>> {
        let mut rows = Vec::new();
        for name in &config.at.verify {
            let step = config
                .steps
                .get(name)
                .with_context(|| format!("missing step {name:?}"))?;
            steps::run_step(
                root,
                name,
                step,
                self.plan_path(),
                None,
                WritePolicy::Enforced,
            )?;
            rows.push(StepRow::new(name, None, "verify", StepOutcome::Ran));
        }
        for pkg in &self.packages {
            let spec = config.find(&pkg.name)?;
            let target = self.target(&pkg.name, &pkg.version);
            for name in &spec.at.verify {
                let step = config
                    .steps
                    .get(name)
                    .with_context(|| format!("missing step {name:?}"))?;
                steps::run_step(
                    root,
                    name,
                    step,
                    self.plan_path(),
                    Some(&target),
                    WritePolicy::Enforced,
                )?;
                rows.push(StepRow::new(
                    name,
                    Some(pkg.name.clone()),
                    "verify",
                    StepOutcome::Ran,
                ));
            }
        }
        Ok(rows)
    }

    /// Run all run-wide and per-package `released` steps after finalization,
    /// evaluating each step's `check` first so completed steps report
    /// `already`.
    pub(super) fn run_released(&self, config: &Config, root: &Path) -> Result<Vec<StepRow>> {
        let mut rows = Vec::new();
        for name in &config.at.released {
            let step = config
                .steps
                .get(name)
                .with_context(|| format!("missing step {name:?}"))?;
            let outcome = steps::run_released_step(root, name, step, self.plan_path(), None)?;
            rows.push(StepRow::new(name, None, "released", outcome));
        }
        for pkg in &self.packages {
            let spec = config.find(&pkg.name)?;
            let target = self.target(&pkg.name, &pkg.version);
            for name in &spec.at.released {
                let step = config
                    .steps
                    .get(name)
                    .with_context(|| format!("missing step {name:?}"))?;
                let outcome =
                    steps::run_released_step(root, name, step, self.plan_path(), Some(&target))?;
                rows.push(StepRow::new(
                    name,
                    Some(pkg.name.clone()),
                    "released",
                    outcome,
                ));
            }
        }
        Ok(rows)
    }
}

fn map_tags_from_releases(tags: &[TagRelease]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for tag in tags {
        for pkg in &tag.plan.packages {
            map.insert(pkg.name.clone(), tag.plan.tag.clone());
        }
    }
    map
}
