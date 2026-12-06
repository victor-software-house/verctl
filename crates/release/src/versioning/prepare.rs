use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use verctl_core::changelog::Dependency;
use verctl_core::config::{Config, PackageSpec, Prerelease};
use verctl_core::detect::Owner;
use verctl_core::driver::Driver;
use verctl_core::fragment::{Bump, Fragment, PrereleaseIntent};
use verctl_core::lockfile::{self, Kind, Lockfile, Member};
use verctl_core::{bump, dependents, detect, members, process};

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

/// CLI or workflow-dispatch prerelease action requested for a `version` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionAction {
    /// Start or switch targeted packages to this prerelease tag.
    Prerelease(Prerelease),
    /// Promote targeted prerelease packages back to stable.
    Promote,
}

/// Explicit prerelease transitions requested for one `bump` run, scoped
/// either to named packages or to every package in the config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    /// Explicit prerelease transition per package name.
    pub per_package: BTreeMap<String, PrereleaseIntent>,
    /// Transition applied to every package not listed in `per_package`.
    pub default: Option<PrereleaseIntent>,
}

impl Overrides {
    /// Build validated overrides for a CLI or workflow-dispatch `bump`
    /// action and optional `--package` filter.
    ///
    /// # Errors
    ///
    /// Returns an error when `packages` is non-empty without an `action`, or
    /// when any package name is not declared in `config`.
    pub fn for_action(
        config: &Config,
        action: Option<VersionAction>,
        packages: &[String],
    ) -> Result<Self> {
        let Some(action) = action else {
            ensure!(
                packages.is_empty(),
                "--package requires --prerelease or --promote"
            );
            return Ok(Self::default());
        };
        let intent = match action {
            VersionAction::Prerelease(tag) => PrereleaseIntent::Tag(tag),
            VersionAction::Promote => PrereleaseIntent::Promote,
        };
        let trimmed: Vec<String> = packages
            .iter()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .collect();
        if trimmed.is_empty() {
            return Ok(Self {
                per_package: BTreeMap::new(),
                default: Some(intent),
            });
        }
        let known: Vec<&str> = config
            .packages
            .iter()
            .map(|spec| spec.name.as_str())
            .collect();
        let mut per_package = BTreeMap::new();
        for name in trimmed {
            if config.find(&name).is_err() {
                bail!(
                    "unknown package {name:?}; declared packages: {}",
                    known.join(", ")
                );
            }
            per_package.insert(name, intent.clone());
        }
        Ok(Self {
            per_package,
            default: None,
        })
    }

    fn resolved(&self, name: &str) -> Option<(&PrereleaseIntent, OverrideScope)> {
        self.per_package.get(name).map_or_else(
            || {
                self.default
                    .as_ref()
                    .map(|intent| (intent, OverrideScope::All))
            },
            |intent| Some((intent, OverrideScope::Named)),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OverrideScope {
    Named,
    All,
}

/// Fold the fragments into one bump per package, and leave out each package
/// whose version stays.
///
/// When `.config/ver.toml` omits `prerelease`, a manifest already on a counted
/// prerelease (`<base>-<tag>.<count>`) stays on `<tag>` automatically across
/// subsequent bumps and stays unchanged when no fragment is pending.
/// A package moves without a pending bump when its static `prerelease` tag
/// advances, a fragment requests `<bump>-<tag>` or `promote`, or `bump`
/// receives `--prerelease` or `--promote`.
///
/// # Errors
///
/// Returns an error when:
///
/// - a fragment names a package the config does not declare,
/// - fragments carry conflicting prerelease intents for one package,
/// - promotion is requested on a non-prerelease package or a package whose
///   `.config/ver.toml` statically pins `prerelease`,
/// - a package's driver or manifest cannot be resolved or read,
/// - its current version cannot be read, or
/// - [`bump::apply_with`] refuses the bump.
pub fn plan(config: &Config, fragments: &[Fragment], root: &Path) -> Result<Vec<PlanEntry>> {
    plan_with_dependencies(config, fragments, root).map(|(entries, _)| entries)
}

/// Rewritten out-of-range workspace dependency requirements keyed by dependent
/// package name.
pub type DependentRewrites = BTreeMap<String, Vec<dependents::Rewrite>>;

/// Like [`plan`], also returning each package's rewritten out-of-range
/// workspace dependencies.
///
/// Any declared package whose manifest has a dependency requirement that no
/// longer admits a bumped workspace package's new version gets that
/// requirement rewritten.
/// It is also bumped by a patch unless already bumped, and participates in the
/// same fixed-point cascade for transitive dependents.
///
/// # Errors
///
/// Returns an error under the conditions of [`plan`], or when a manifest's
/// dependency requirements cannot be parsed.
pub fn plan_with_dependencies(
    config: &Config,
    fragments: &[Fragment],
    root: &Path,
) -> Result<(Vec<PlanEntry>, DependentRewrites)> {
    plan_with_overrides(config, fragments, root, &Overrides::default())
}

/// Like [`plan_with_dependencies`], applying explicit prerelease [`Overrides`]
/// from CLI flags, workflow inputs, or Version PR replay.
///
/// # Errors
///
/// Returns an error under the conditions of [`plan_with_dependencies`], or
/// when `overrides` requests `--promote` while no targeted package is on a
/// prerelease version.
pub fn plan_with_overrides(
    config: &Config,
    fragments: &[Fragment],
    root: &Path,
    overrides: &Overrides,
) -> Result<(Vec<PlanEntry>, DependentRewrites)> {
    let folded = fold_fragments(config, fragments)?;
    let mut entries: BTreeMap<String, PlanEntry> = BTreeMap::new();
    let mut promoted_any = false;
    for (name, demand) in folded {
        let spec = config.find(&name)?;
        let current = spec.current(config, root)?;
        let target = resolve_prerelease_target(
            spec,
            &current.version,
            demand.intent.as_ref(),
            overrides.resolved(&name),
        )?;
        let is_prerelease = is_counted_or_raw_prerelease(&current.version);
        if demand.bump == Bump::None && !is_prerelease {
            if let Some(PrereleaseIntent::Tag(tag)) = &demand.intent {
                bail!(
                    "package {name} ({}) is not a prerelease; use a bump such as `patch-{}` or `minor-{}` to enter prerelease {:?}",
                    current.version,
                    tag.as_str(),
                    tag.as_str(),
                    tag.as_str(),
                );
            }
            continue;
        }
        let first = if spec.first_minor {
            bump::FirstRelease::Minor
        } else {
            bump::FirstRelease::Patch
        };
        let to = bump::apply_with(&current.version, demand.bump, first, target.as_ref())
            .with_context(|| format!("package {name}"))?;
        if to == current.version {
            continue;
        }
        if is_prerelease && target.is_none() {
            promoted_any = true;
        }
        current
            .driver
            .accepts(&current.raw, &to)
            .with_context(|| format!("package {name}: {}", current.path.display()))?;
        entries.insert(
            name.clone(),
            PlanEntry {
                name,
                from: current.version,
                to,
                bump: demand.bump,
                path: current.path,
                driver: current.driver,
            },
        );
    }
    if overrides.default == Some(PrereleaseIntent::Promote) && !promoted_any {
        bail!("no package is currently on a prerelease version to promote");
    }
    let rewrites = cascade_dependents(config, root, overrides, &mut entries)?;
    Ok((entries.into_values().collect(), rewrites))
}

struct FragmentDemand {
    bump: Bump,
    intent: Option<PrereleaseIntent>,
    intent_source: Option<PathBuf>,
}

fn fold_fragments(
    config: &Config,
    fragments: &[Fragment],
) -> Result<BTreeMap<String, FragmentDemand>> {
    let mut by_name: BTreeMap<String, FragmentDemand> = BTreeMap::new();
    for fragment in fragments {
        for package in &fragment.packages {
            let demand = by_name
                .entry(package.name.clone())
                .or_insert(FragmentDemand {
                    bump: Bump::None,
                    intent: None,
                    intent_source: None,
                });
            if package.bump > demand.bump {
                demand.bump = package.bump;
            }
            if let Some(next_intent) = &package.prerelease {
                merge_intent(demand, &package.name, next_intent, &fragment.path)?;
            }
        }
    }
    for spec in &config.packages {
        by_name.entry(spec.name.clone()).or_insert(FragmentDemand {
            bump: Bump::None,
            intent: None,
            intent_source: None,
        });
    }
    Ok(by_name)
}

fn merge_intent(
    demand: &mut FragmentDemand,
    package: &str,
    next: &PrereleaseIntent,
    source: &Path,
) -> Result<()> {
    match (&demand.intent, next) {
        (None, _) => {
            demand.intent = Some(next.clone());
            demand.intent_source = Some(source.to_path_buf());
        }
        (Some(PrereleaseIntent::Promote), PrereleaseIntent::Promote) => {}
        (Some(PrereleaseIntent::Tag(existing)), PrereleaseIntent::Tag(incoming)) => {
            if incoming.as_str() > existing.as_str() {
                demand.intent = Some(PrereleaseIntent::Tag(incoming.clone()));
                demand.intent_source = Some(source.to_path_buf());
            }
        }
        (Some(_), _) => {
            let first = demand
                .intent_source
                .as_deref()
                .map_or_else(String::new, |path| path.display().to_string());
            bail!(
                "package {package}: conflicting prerelease intents in {first} and {}",
                source.display()
            );
        }
    }
    Ok(())
}

fn is_counted_or_raw_prerelease(version: &str) -> bool {
    !bump::unreleased(version) && Version::parse(version).is_ok_and(|ver| !ver.pre.is_empty())
}

fn resolve_prerelease_target(
    spec: &PackageSpec,
    current_version: &str,
    fragment_intent: Option<&PrereleaseIntent>,
    cli_override: Option<(&PrereleaseIntent, OverrideScope)>,
) -> Result<Option<Prerelease>> {
    let is_prerelease = is_counted_or_raw_prerelease(current_version);
    let requested =
        cli_override.or_else(|| fragment_intent.map(|intent| (intent, OverrideScope::Named)));
    if let Some((intent, scope)) = requested {
        return match intent {
            PrereleaseIntent::Tag(tag) => Ok(Some(tag.clone())),
            PrereleaseIntent::Promote => {
                if let Some(pinned) = &spec.prerelease
                    && (scope == OverrideScope::Named || is_prerelease)
                {
                    bail!(
                        "package {}: cannot promote while config sets `prerelease = {:?}`; remove `prerelease` from config first",
                        spec.name,
                        pinned.as_str()
                    );
                }
                if !is_prerelease {
                    if scope == OverrideScope::Named {
                        bail!(
                            "package {} ({current_version}) is not a prerelease, so it cannot promote",
                            spec.name
                        );
                    }
                    return Ok(spec.prerelease.clone());
                }
                Ok(None)
            }
        };
    }
    if let Some(pinned) = &spec.prerelease {
        return Ok(Some(pinned.clone()));
    }
    Ok(bump::current_prerelease(current_version))
}

/// Deduplicated [`Dependency`] list per package for rendering changelog
/// `Updated dependencies:` sections from [`plan_with_dependencies`] rewrites.
#[must_use]
pub fn changelog_dependencies(rewrites: &DependentRewrites) -> BTreeMap<String, Vec<Dependency>> {
    rewrites
        .iter()
        .map(|(pkg, list)| {
            let mut seen = BTreeSet::new();
            let mut deps = Vec::new();
            for rewrite in list {
                let key = (rewrite.name.as_str(), rewrite.new_version.as_str());
                if seen.insert(key) {
                    deps.push(Dependency {
                        name: rewrite.name.clone(),
                        new_version: rewrite.new_version.clone(),
                    });
                }
            }
            (pkg.clone(), deps)
        })
        .collect()
}

fn bumped_map(entries: &[PlanEntry]) -> BTreeMap<String, Version> {
    let mut map = BTreeMap::new();
    for entry in entries {
        if entry.from == entry.to {
            continue;
        }
        let Ok(version) = Version::parse(&entry.to) else {
            continue;
        };
        match lockfile::declared_name(&entry.path) {
            Some(declared) => {
                map.insert(declared, version);
            }
            None => {
                map.insert(entry.name.clone(), version);
            }
        }
    }
    map
}

fn cascade_dependents(
    config: &Config,
    root: &Path,
    overrides: &Overrides,
    entries: &mut BTreeMap<String, PlanEntry>,
) -> Result<DependentRewrites> {
    let mut all_rewrites = BTreeMap::new();
    let currents = config
        .packages
        .iter()
        .filter(|spec| !spec.marker)
        .map(|spec| Ok((spec, spec.current(config, root)?)))
        .collect::<Result<Vec<_>>>()?;
    let max_passes = config.packages.len().saturating_add(1);
    for _ in 0..max_passes {
        let entry_list: Vec<PlanEntry> = entries.values().cloned().collect();
        let bumped = bumped_map(&entry_list);
        if bumped.is_empty() {
            break;
        }
        let mut changed = false;
        for (spec, current) in &currents {
            let rewrites = dependents::plan_rewrites(&current.path, &current.raw, &bumped)?;
            if rewrites.is_empty() {
                continue;
            }
            if !entries.contains_key(&spec.name) {
                if bump::unreleased(&current.version) {
                    continue;
                }
                let first = if spec.first_minor {
                    bump::FirstRelease::Minor
                } else {
                    bump::FirstRelease::Patch
                };
                let target = resolve_prerelease_target(
                    spec,
                    &current.version,
                    None,
                    overrides.resolved(&spec.name),
                )?;
                let to = bump::apply_with(&current.version, Bump::Patch, first, target.as_ref())
                    .with_context(|| format!("package {}", spec.name))?;
                if to != current.version {
                    current.driver.accepts(&current.raw, &to).with_context(|| {
                        format!("package {}: {}", spec.name, current.path.display())
                    })?;
                    entries.insert(
                        spec.name.clone(),
                        PlanEntry {
                            name: spec.name.clone(),
                            from: current.version.clone(),
                            to,
                            bump: Bump::Patch,
                            path: current.path.clone(),
                            driver: current.driver.clone(),
                        },
                    );
                    changed = true;
                }
            }
            all_rewrites.insert(spec.name.clone(), rewrites);
        }
        if !changed {
            break;
        }
    }
    Ok(all_rewrites)
}

/// Write each new version and any out-of-range workspace dependency
/// requirements.
///
/// # Errors
///
/// Returns an error when a manifest cannot be read or written, or when its
/// driver cannot write the new version. Manifests written before the failing
/// entry stay changed.
pub fn apply_plan(entries: &[PlanEntry]) -> Result<()> {
    let bumped = bumped_map(entries);
    for entry in entries {
        if entry.from == entry.to {
            continue;
        }
        let raw = entry.driver.source(&entry.path)?;
        let updated = entry.driver.write(&raw, &entry.to)?;
        let (updated, _) = dependents::apply_rewrites(&entry.path, &updated, &bumped)?;
        fs::write(&entry.path, updated).with_context(|| entry.path.display().to_string())?;
    }
    Ok(())
}

/// Rewrite out-of-range workspace dependency requirements in declared
/// manifests that were not bumped themselves (such as unreleased `0.0.0`
/// dependents), returning each modified manifest path.
///
/// # Errors
///
/// Returns an error when a manifest cannot be read, parsed, or written.
pub fn apply_unbumped_dependents(
    config: &Config,
    root: &Path,
    entries: &[PlanEntry],
) -> Result<Vec<PathBuf>> {
    let bumped = bumped_map(entries);
    if bumped.is_empty() {
        return Ok(Vec::new());
    }
    let bumped_names: BTreeSet<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    let mut written = Vec::new();
    for spec in &config.packages {
        if spec.marker || bumped_names.contains(spec.name.as_str()) {
            continue;
        }
        let current = spec.current(config, root)?;
        let (updated, rewrites) = dependents::apply_rewrites(&current.path, &current.raw, &bumped)?;
        if !rewrites.is_empty() {
            fs::write(&current.path, updated)
                .with_context(|| current.path.display().to_string())?;
            written.push(current.path);
        }
    }
    Ok(written)
}

/// Insert lockfile owner steps for any manifest in `manifests` whose owner is
/// not already present in `steps`, keeping lockfile refreshes ahead of
/// repository-declared `after` hooks.
pub fn append_owner_steps(steps: &mut Vec<Step>, manifests: &[PathBuf]) {
    for manifest in manifests {
        let mut owners = Vec::new();
        if let Some(owner) = detect::owner(manifest) {
            owners.push(owner);
        }
        owners.extend(detect::excluded_cargo_owners(
            manifest,
            &cargo_moved_names(manifest, None),
        ));
        for owner in owners {
            if !steps
                .iter()
                .any(|ran| ran.argv == owner.argv && ran.dir == owner.dir)
            {
                let at = steps
                    .iter()
                    .position(|step| step.lockfile.is_none())
                    .unwrap_or(steps.len());
                steps.insert(
                    at,
                    Step {
                        argv: owner.argv,
                        dir: owner.dir,
                        lockfile: owner.lockfile,
                    },
                );
            }
        }
    }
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
/// of each bumped manifest's lockfile ([`detect::owner`]), or the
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
    steps_filtered(entries, prepare_after, cwd, &BTreeSet::new())
}

/// Like [`steps`], skipping the inferred lockfile owner for any package that
/// declares a Lockfile step override (directly or via its ecosystem).
#[must_use]
pub fn steps_for_config(config: &Config, entries: &[PlanEntry], cwd: &Path) -> Vec<Step> {
    let overridden: BTreeSet<&str> = config
        .packages
        .iter()
        .filter(|spec| spec.lockfile_step(config).is_some())
        .map(|spec| spec.name.as_str())
        .collect();
    steps_filtered(entries, config.prepare.after.as_deref(), cwd, &overridden)
}

fn steps_filtered(
    entries: &[PlanEntry],
    prepare_after: Option<&[String]>,
    cwd: &Path,
    overridden: &BTreeSet<&str>,
) -> Vec<Step> {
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
        let is_overridden = overridden.contains(entry.name.as_str());
        if let Some(after) = entry.driver.after() {
            match detect::owner(&entry.path) {
                Some(owner) if owner.command() == after => {
                    if !is_overridden && idle(entry, &owner) != Some(true) {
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
        if !is_overridden {
            let moved_names = cargo_moved_names(&entry.path, Some(&entry.name));
            for excluded in detect::excluded_cargo_owners(&entry.path, &moved_names) {
                push(Step {
                    argv: excluded.argv,
                    dir: excluded.dir,
                    lockfile: excluded.lockfile,
                });
            }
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

pub(crate) fn cargo_moved_names(manifest: &Path, entry_name: Option<&str>) -> BTreeSet<String> {
    if manifest.file_name().and_then(OsStr::to_str) != Some("Cargo.toml") {
        return BTreeSet::new();
    }
    let mut names = BTreeSet::new();
    if let Some(name) = entry_name {
        names.insert(name.to_owned());
    }
    names.extend(lockfile::declared_name(manifest));
    if let Ok(versions) = members::versions(manifest) {
        names.extend(versions.into_keys());
    }
    names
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
