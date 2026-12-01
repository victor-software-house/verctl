use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use verctl_core::config::Config;
use verctl_core::detect::Owner;
use verctl_core::driver::Driver;
use verctl_core::fragment::{Bump, Fragment};
use verctl_core::lockfile::{self, Kind, Lockfile, Member};
use verctl_core::{bump, detect, process};

/// One package's planned version change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEntry {
    /// Package name.
    pub name: String,
    /// Version now.
    pub from: String,
    /// Version after the bump.
    pub to: String,
    /// Largest bump among the fragments naming it.
    pub bump: Bump,
    /// Manifest path.
    pub path: PathBuf,
    /// Driver that reads and writes the manifest's version.
    pub driver: Driver,
}

/// Fold the fragments into one bump per package, and leave out each package
/// whose version stays.
///
/// A package no fragment bumps still moves in two cases, both read from its
/// manifest and the config:
///
/// - its version is a prerelease and `prerelease` is omitted: the stable
///   release;
/// - its version is a prerelease of another tag than `prerelease`: the first
///   candidate of the new tag.
///
/// Such an entry has [`Bump::None`] and a `to` that differs from its `from`.
/// Only a version that parses as semver and contains a prerelease is read this
/// way, so a package whose version is not semver fails the plan only when a
/// fragment names it. A prerelease of `0.0.0`, such as `0.0.0-dev`, is the
/// placeholder of a package that has not released ([`bump::unreleased`]), so
/// it moves only when a fragment names it.
///
/// # Errors
///
/// Returns an error when:
///
/// - a fragment names a package the config does not declare,
/// - a package's driver or manifest cannot be resolved or read,
/// - its current version cannot be read, or
/// - [`verctl_core::bump::apply_with`] refuses the bump.
pub fn plan(config: &Config, fragments: &[Fragment], root: &Path) -> Result<Vec<PlanEntry>> {
    let mut by_name: BTreeMap<&str, Bump> = BTreeMap::new();
    for fragment in fragments {
        for package in &fragment.packages {
            let bump = by_name.entry(package.name.as_str()).or_insert(Bump::None);
            if package.bump > *bump {
                *bump = package.bump;
            }
        }
    }
    for spec in &config.packages {
        by_name.entry(spec.name.as_str()).or_insert(Bump::None);
    }
    let mut plan = Vec::new();
    for (name, bump) in by_name {
        let spec = config.find(name)?;
        let current = spec.current(config, root)?;
        if bump == Bump::None
            && (bump::unreleased(&current.version)
                || !semver::Version::parse(&current.version)
                    .is_ok_and(|version| !version.pre.is_empty()))
        {
            continue;
        }
        let first = if spec.first_minor {
            bump::FirstRelease::Minor
        } else {
            bump::FirstRelease::Patch
        };
        let to = bump::apply_with(&current.version, bump, first, spec.prerelease.as_ref())
            .with_context(|| format!("package {name}"))?;
        if to == current.version {
            continue;
        }
        current
            .driver
            .accepts(&current.raw, &to)
            .with_context(|| format!("package {name}: {}", current.path.display()))?;
        plan.push(PlanEntry {
            name: name.to_owned(),
            from: current.version,
            to,
            bump,
            path: current.path,
            driver: current.driver,
        });
    }
    Ok(plan)
}

/// Write each new version.
///
/// # Errors
///
/// Returns an error when a manifest cannot be read or written, or when its
/// driver cannot write the new version. Manifests written before the failing
/// entry stay changed.
pub fn apply_plan(entries: &[PlanEntry]) -> Result<()> {
    for entry in entries {
        if entry.from == entry.to {
            continue;
        }
        let raw = entry.driver.source(&entry.path)?;
        let updated = entry.driver.write(&raw, &entry.to)?;
        fs::write(&entry.path, updated).with_context(|| entry.path.display().to_string())?;
    }
    Ok(())
}

/// A command the version step runs once the files it writes are written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The command.
    pub argv: Vec<String>,
    /// Where it runs.
    pub dir: PathBuf,
    /// The lockfile it rewrites, which the Version PR commits. Only a detected
    /// owner's command sets it. A command a repository declares stages what it
    /// writes through `prepare.stage`.
    pub lockfile: Option<PathBuf>,
}

impl Step {
    /// The argv joined by spaces, as the report's `after` lists it.
    #[must_use]
    pub fn command(&self) -> String {
        self.argv.join(" ")
    }
}

/// The commands the version step runs after the bumps, each once: the owner
/// of each bumped manifest's lockfile ([`verctl_core::detect::owner`]), or the
/// package's own `after`, then `prepare.after`.
///
/// A lockfile refresh belongs to the version step, so a lockfile on the
/// Version PR comes from its owner and never from a hand edit. An owner whose
/// lockfile verctl parses and records no version for the bumped package has
/// nothing to refresh, so it does not run and its lockfile stays out of the
/// Version PR ([`Lockfile::is_idle_for`]). A lockfile verctl cannot read or
/// parse leaves the owner in. A package's own `after` and `prepare.after` run
/// in `cwd`, as `prepare.after` always has; a command already listed for the
/// same directory runs once.
#[must_use]
pub fn steps(entries: &[PlanEntry], prepare_after: Option<&[String]>, cwd: &Path) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    let mut push = |step: Step| {
        if !steps
            .iter()
            .any(|ran| ran.argv == step.argv && ran.dir == step.dir)
        {
            steps.push(step);
        }
    };
    for entry in entries {
        if entry.from == entry.to {
            continue;
        }
        let Some(after) = entry.driver.after() else {
            continue;
        };
        match detect::owner(&entry.path) {
            Some(owner) if owner.command() == after => {
                if idle(entry, &owner) != Some(true) {
                    push(Step {
                        argv: owner.argv,
                        dir: owner.dir,
                        lockfile: owner.lockfile,
                    });
                }
            }
            Some(_) | None => push(Step {
                argv: after.split_whitespace().map(str::to_owned).collect(),
                dir: cwd.to_path_buf(),
                lockfile: None,
            }),
        }
    }
    if let Some(argv) = prepare_after {
        push(Step {
            argv: argv.to_vec(),
            dir: cwd.to_path_buf(),
            lockfile: None,
        });
    }
    steps
}

/// Whether the bump of `entry` cannot change the lockfile of `owner`, or
/// `None` when that is not known: the owner has no lockfile, or verctl does
/// not parse it, or a file cannot be read.
fn idle(entry: &PlanEntry, owner: &Owner) -> Option<bool> {
    let lock = owner.lockfile.as_deref()?;
    let Kind::Parsed(format) = lockfile::kind(lock)? else {
        return None;
    };
    let parsed = Lockfile::parse(format, &fs::read_to_string(lock).ok()?).ok()?;
    let manifest = entry.path.canonicalize().ok()?;
    let mut names = BTreeSet::from([entry.name.clone()]);
    names.extend(lockfile::declared_name(&manifest));
    Some(parsed.is_idle_for(format, lock.parent()?, &Member::new(manifest, names)))
}

/// Run each step in order, streaming its output to stderr.
///
/// # Errors
///
/// Returns an error naming the first command that fails or runs longer than
/// five minutes. Steps before it have run.
pub fn run_steps(steps: &[Step]) -> Result<()> {
    for step in steps {
        process::run_inherit_in(&step.argv, Some(&step.dir), Duration::from_mins(5))
            .with_context(|| format!("version step `{}`", step.command()))?;
    }
    Ok(())
}
