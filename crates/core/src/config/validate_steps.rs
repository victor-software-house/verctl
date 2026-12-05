//! Validation rules for `steps`, `at`, `ecosystems`, and per-package block
//! overrides in `.config/ver.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ctl_core::validate;

use super::{AttachPoints, Config, EcosystemSpec, PackageSpec, StepSpec};

/// Built-in ecosystem names inferred from `Cargo.toml` and `package.json`.
pub(super) const BUILTIN_ECOSYSTEMS: [&str; 2] = ["cargo", "bun"];

/// A `writes` path must be non-empty and stay inside the repository root.
pub(super) fn inside_the_repo_str(path: &str, config: &Config) -> garde::Result {
    if path.trim().is_empty() {
        return Err(garde::Error::new(
            "must name a path relative to the repository root",
        ));
    }
    validate::inside_the_repo(Path::new(path), config)
}

/// Each declared step sets exactly one of `task` or `run` with a non-empty
/// command.
pub(super) fn steps_are_well_formed(
    steps: &BTreeMap<String, StepSpec>,
    _: &Config,
) -> garde::Result {
    for (name, step) in steps {
        match (&step.task, &step.run) {
            (Some(_), Some(_)) => {
                return Err(garde::Error::new(format!(
                    "{name}: set either task or run, not both"
                )));
            }
            (None, None) => {
                return Err(garde::Error::new(format!(
                    "{name}: must set either task or run"
                )));
            }
            (Some(task), None) => {
                if task.trim().is_empty() {
                    return Err(garde::Error::new(format!(
                        "{name}.task: must name a mise task"
                    )));
                }
            }
            (None, Some(argv)) => {
                if argv.is_empty() || argv[0].trim().is_empty() {
                    return Err(garde::Error::new(format!(
                        "{name}.run: must name a program (at least one non-empty argument)"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Every declared step must be referenced somewhere in `.config/ver.toml` so
/// dead step declarations fail at load time.
pub(super) fn every_step_is_referenced(
    steps: &BTreeMap<String, StepSpec>,
    config: &Config,
) -> garde::Result {
    let mut referenced: BTreeSet<&str> = config.at.all_names().collect();
    for package in &config.packages {
        referenced.extend(package.at.all_names());
        if let Some(step) = package.lockfile.as_deref() {
            referenced.insert(step);
        }
        if let Some(step) = package.publish_step() {
            referenced.insert(step);
        }
    }
    for ecosystem in config.ecosystems.values() {
        referenced.extend(ecosystem.step_names());
    }
    for id in steps.keys() {
        if !referenced.contains(id.as_str()) {
            return Err(garde::Error::new(format!(
                "{id:?} is declared and nothing references it; attach it under at, a package block, or ecosystems, or remove it"
            )));
        }
    }
    Ok(())
}

/// Each declared ecosystem names valid steps, declares at least one block,
/// does not shadow a built-in name, and is referenced by at least one package.
pub(super) fn ecosystems_are_valid(
    ecosystems: &BTreeMap<String, EcosystemSpec>,
    config: &Config,
) -> garde::Result {
    let used: BTreeSet<&str> = config
        .packages
        .iter()
        .filter_map(|package| package.ecosystem.as_deref())
        .collect();
    for (name, ecosystem) in ecosystems {
        if BUILTIN_ECOSYSTEMS.contains(&name.as_str()) {
            return Err(garde::Error::new(format!(
                "{name:?} is a built-in ecosystem; choose another name or override individual blocks on the package"
            )));
        }
        let mut count = 0usize;
        for (block, step_name) in [
            ("manifest", ecosystem.manifest.as_deref()),
            ("lockfile", ecosystem.lockfile.as_deref()),
            ("artifact", ecosystem.artifact.as_deref()),
            ("publish", ecosystem.publish.as_deref()),
            ("registry", ecosystem.registry.as_deref()),
        ] {
            let Some(step_name) = step_name else {
                continue;
            };
            count += 1;
            if !config.steps.contains_key(step_name) {
                return Err(garde::Error::new(format!(
                    "{name}.{block} names {step_name:?}, which is not declared under steps"
                )));
            }
        }
        if count == 0 {
            return Err(garde::Error::new(format!(
                "{name}: must declare at least one block (manifest, lockfile, artifact, publish, or registry)"
            )));
        }
        if !used.contains(name.as_str()) {
            return Err(garde::Error::new(format!(
                "{name:?} is declared and no package selects it; set ecosystem: {name} on a package or remove it"
            )));
        }
    }
    Ok(())
}

/// Validate run-wide lifecycle attachments under top-level `at`.
pub(super) fn top_level_at_is_valid(at: &AttachPoints, config: &Config) -> garde::Result {
    validate_attach_points("at", at, config)
}

/// Validate per-package `ecosystem`, `lockfile`, `publish` step references,
/// and `packages[].at` attachments.
pub(super) fn package_blocks_are_valid(packages: &[PackageSpec], config: &Config) -> garde::Result {
    for package in packages {
        if let Some(ecosystem) = package.ecosystem.as_deref()
            && !BUILTIN_ECOSYSTEMS.contains(&ecosystem)
            && !config.ecosystems.contains_key(ecosystem)
        {
            return Err(garde::Error::new(format!(
                "packages[{}].ecosystem names {ecosystem:?}, which is neither a built-in (cargo, bun) nor declared under ecosystems",
                package.name
            )));
        }
        if let Some(lockfile_step) = package.lockfile.as_deref()
            && !config.steps.contains_key(lockfile_step)
        {
            return Err(garde::Error::new(format!(
                "packages[{}].lockfile names {lockfile_step:?}, which is not declared under steps",
                package.name
            )));
        }
        if let Some(publish_step) = package.publish_step()
            && !config.steps.contains_key(publish_step)
        {
            return Err(garde::Error::new(format!(
                "packages[{}].publish names {publish_step:?}, which is not declared under steps",
                package.name
            )));
        }
        validate_attach_points(
            &format!("packages[{}].at", package.name),
            &package.at,
            config,
        )?;
    }
    Ok(())
}

/// Validate one `AttachPoints` mapping against `config.steps`.
fn validate_attach_points(prefix: &str, at: &AttachPoints, config: &Config) -> garde::Result {
    for (point, names) in [
        ("version", &at.version),
        ("verify", &at.verify),
        ("released", &at.released),
    ] {
        let mut seen = BTreeSet::new();
        for name in names {
            if !seen.insert(name.as_str()) {
                return Err(garde::Error::new(format!(
                    "{prefix}.{point} lists {name:?} twice; remove one"
                )));
            }
            let Some(step) = config.steps.get(name) else {
                return Err(garde::Error::new(format!(
                    "{prefix}.{point} names {name:?}, which is not declared under steps"
                )));
            };
            if point == "verify" && !step.writes.is_empty() {
                return Err(garde::Error::new(format!(
                    "{prefix}.verify names {name:?}, which declares writes; verify steps may change nothing, so remove its writes or attach it to version"
                )));
            }
            if point == "released" && step.check.is_none() {
                return Err(garde::Error::new(format!(
                    "{prefix}.released names {name:?}, which declares no check; add a check command so a rerun skips work already done"
                )));
            }
        }
    }
    Ok(())
}
