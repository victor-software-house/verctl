//! What a Version PR may change: what the version step writes from the
//! fragments it consumes, and nothing else.
//!
//! The check replays the version step on the merge-base tree in a scratch
//! directory. The replay plans the fragments there, writes each manifest
//! through its driver, applies each pin, prepends each CHANGELOG section, and
//! removes each consumed fragment. It compares the result with the working
//! tree exactly.
//!
//! The replay runs no lockfile owner and no `prepare.after` command, and
//! reaches no network, so it gives the same answer with or without a
//! registry. The check reads a lockfile through [`lockfile`]
//! instead: only the workspace versions the plan moves may change in it.
//!
//! Each served file must equal its template's render at the versions on HEAD.
//! Any path that `prepare.stage` names at the merge-base may change, since
//! `prepare.after` writes it.
//! A lockfile verctl parses is the exception: only a workspace version the
//! plan moves may change in it.
//! The Version PR's review covers the rest of the content.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fmt, fs};

use anyhow::{Context, Result, bail};
use ctl_core::formatdoc;
use semver::Version;
use verctl_core::config::Config;
use verctl_core::fragment::PrereleaseIntent;
use verctl_core::lockfile::{self, Kind, Member};
use verctl_core::{bump, detect, fragment, members, pins};
use verctl_git::{self as git, MergeBase};

use crate::prepare::{self, Overrides, PlanEntry};
use crate::{release, templates};

mod changelog;
mod diff;

pub(crate) use diff::{Scratch, inside, relative};
use diff::{describe, lock_changes, stale_locks};

/// Marker error attached when the config cannot load at the
/// merge-base.
/// A caller may skip a rule over it instead of failing.
#[derive(Debug)]
pub struct BaseConfigFailed;

impl fmt::Display for BaseConfigFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the config at the merge-base does not load")
    }
}

/// The most keys a manifest difference names.
pub(super) const KEYS_NAMED: usize = 8;

/// The files `check versions` reads, as its command line names them.
#[derive(Debug, Clone)]
pub struct Inputs {
    pub(crate) config: PathBuf,
    pub(crate) dir: PathBuf,
}

impl Inputs {
    /// The config file and the fragment directory, each as given: relative to
    /// the working directory, or absolute.
    #[must_use]
    pub fn new(config: impl Into<PathBuf>, dir: impl Into<PathBuf>) -> Self {
        Self {
            config: config.into(),
            dir: dir.into(),
        }
    }
}

/// Fail unless the Version PR changes exactly what the version step writes
/// from the merge-base.
///
/// `root` is the directory containing `.config/`, and `config` the config on
/// HEAD, which names the served files. The plan, the pins, and `prepare.stage`
/// come from the config at the merge-base, so a Version PR cannot widen what it
/// may change. Nothing is checked when there is no repository, or no `origin`
/// and none of `candidates`.
///
/// The config at the merge-base may not load, as when this pull request
/// removes a key the running verctl refuses.
/// The replay then has no plan to run, so the check is skipped.
/// The notice names the check and the load error.
///
/// # Errors
///
/// Returns an error listing every difference found:
///
/// - a path the version step does not write;
/// - a manifest, pin, CHANGELOG, or fragment that differs from the replay;
/// - a served file that differs from its render;
/// - a lockfile change other than a planned workspace version.
///
/// It also returns one when the merge-base cannot be read (see
/// [`MergeBase::read`]), or when the fragments there cannot be read or
/// planned. The same applies when the replay cannot be written, or when
/// `cargo metadata` fails on a planned cargo manifest.
pub fn check(
    root: &Path,
    config: &Config,
    inputs: &Inputs,
    candidates: &[String],
) -> Result<Vec<String>> {
    let Some(base) = MergeBase::read(root, candidates)? else {
        return Ok(Vec::new());
    };
    let problems = match problems(root, config, inputs, &base) {
        Ok(problems) => problems,
        Err(error) if error.downcast_ref::<BaseConfigFailed>().is_some() => {
            return Ok(vec![format!(
                "the Version PR content check is skipped: {error:#}"
            )]);
        }
        Err(error) => return Err(error),
    };
    if problems.is_empty() {
        return Ok(Vec::new());
    }
    let count = problems.len();
    let list = problems.join("\n");
    bail!(
        "{}",
        formatdoc! {"
            the Version PR differs from what the version step writes at the merge-base in {count} place(s); run `ver bump --pr` to rewrite it:
            {list}"}
    );
}

/// Whether the working tree deletes a fragment that exists at `base`, as a
/// Version PR does when it consumes one. A Version PR that bumps no version
/// still consumes its fragments, so `check versions` tests whether such a
/// pull request is the Version PR.
///
/// # Errors
///
/// Returns an error when the fragment directory cannot be placed inside the
/// working tree.
pub fn removes_fragment(base: &MergeBase, inputs: &Inputs) -> Result<bool> {
    let dir = inside(base.workdir(), &inputs.dir)?;
    Ok(base.changed().iter().any(|path| {
        let path = Path::new(path);
        path.parent() == Some(dir.as_path())
            && fragment::is_fragment_path(path)
            && !base.workdir().join(path).exists()
    }))
}

fn problems(root: &Path, head: &Config, inputs: &Inputs, base: &MergeBase) -> Result<Vec<String>> {
    let scratch = Scratch::new()?;
    base.write_to(scratch.path())?;
    let workdir = base.workdir();
    let replay = Replay::run(scratch.path(), base, root, inputs)?;
    let mut problems = replay.problems.clone();
    let root = root.canonicalize().context("the config root")?;
    let served = served(&root, head, workdir, &mut problems)?;
    let mut locks = Vec::new();
    let paths: BTreeSet<&String> = base.changed().iter().chain(&replay.written).collect();
    for path in paths {
        if replay.written.contains(path) {
            let expected = git::read_optional(&scratch.path().join(path))?;
            let actual = base.worktree_bytes(path)?;
            if expected != actual {
                problems.push(describe(path, expected.as_deref(), actual.as_deref()));
            }
        } else if !served.contains(path) {
            let staged = replay
                .stage
                .iter()
                .any(|pattern| git::matches_stage(pattern, path));
            match lockfile::kind(Path::new(path)) {
                Some(kind @ Kind::Parsed(_)) => locks.push((path.as_str(), kind)),
                _ if staged => {}
                Some(kind) => locks.push((path.as_str(), kind)),
                None => problems.push(format!("{path}: the version step does not write this file")),
            }
        }
    }
    problems.extend(lock_changes(base, &replay.moved, &locks)?);
    problems.extend(stale_locks(base, &replay.moved)?);
    Ok(problems)
}

/// The version step replayed on the merge-base tree.
struct Replay {
    /// Every path the replay wrote or removed, relative to the working tree.
    written: BTreeSet<String>,
    /// `prepare.stage` at the merge-base.
    stage: Vec<String>,
    /// Every workspace version the plan moves.
    moved: Vec<FileDelta>,
    /// What the replay could not apply, such as a missing CHANGELOG section.
    problems: Vec<String>,
}

/// A workspace version the plan moves, directly or through workspace
/// inheritance.
pub(super) struct FileDelta {
    /// The member, with its manifest relative to the working tree: the manifest
    /// that declares the version, or the planned manifest whose workspace
    /// version it inherits.
    pub(super) member: Member,
    pub(super) from: String,
    pub(super) to: String,
}

impl Replay {
    fn run(scratch: &Path, base: &MergeBase, root: &Path, inputs: &Inputs) -> Result<Self> {
        let workdir = base.workdir();
        let root_rel = inside(workdir, root)?;
        let replay_root = scratch.join(&root_rel);
        let head_root = workdir.join(&root_rel);
        let config = Config::load(&scratch.join(inside(workdir, &inputs.config)?))
            .context(BaseConfigFailed)?;
        let dir_rel = inside(workdir, &inputs.dir)?;
        let fragments = fragment::load_dir(&scratch.join(&dir_rel))?;
        let overrides = infer_prerelease_overrides(&config, &replay_root, &head_root);
        let (plan, dep_rewrites) =
            prepare::plan_with_overrides(&config, &fragments, &replay_root, &overrides)
                .context("the plan of the fragments at the merge-base")?;
        let dep_entries = prepare::changelog_dependencies(&dep_rewrites);
        let consumed = release::contributing_fragments(&plan, &fragments);
        let planned: Vec<(String, String)> = plan
            .iter()
            .map(|entry| (entry.name.clone(), entry.to.clone()))
            .collect();
        let cargo = cargo_manifests(&plan, scratch, workdir)?;
        let before = cargo_versions(&cargo)?;
        prepare::apply_plan(&plan)?;
        let extra_dependents = prepare::apply_unbumped_dependents(&config, &replay_root, &plan)?;
        let after = cargo_versions(&cargo)?;
        let mut written = BTreeSet::new();
        for entry in &plan {
            written.insert(relative(&entry.path, scratch)?);
        }
        for path in extra_dependents {
            written.insert(relative(&path, scratch)?);
        }
        for path in pins::write(&replay_root, &config.pins, &planned)? {
            written.insert(relative(&path, scratch)?);
        }
        let problems = changelog::replay(
            &changelog::Context {
                scratch,
                replay_root: &replay_root,
                base,
                dir_rel: &dir_rel,
                config: &config,
                plan: &plan,
                fragments: &fragments,
                dependencies: &dep_entries,
            },
            &mut written,
        )?;
        for consumed in consumed {
            fs::remove_file(&consumed.path)
                .with_context(|| format!("remove {}", consumed.path.display()))?;
            written.insert(relative(&consumed.path, scratch)?);
        }
        let header_path = scratch.join(&dir_rel).join(fragment::RELEASE_HEADER_FILE);
        if !plan.is_empty() && header_path.is_file() {
            fs::remove_file(&header_path)
                .with_context(|| format!("remove {}", header_path.display()))?;
            written.insert(relative(&header_path, scratch)?);
        }
        let mut moved = Vec::new();
        for entry in &plan {
            let manifest = relative(&entry.path, scratch)?;
            let mut names = BTreeSet::from([entry.name.clone()]);
            names.extend(lockfile::declared_name(&entry.path));
            moved.push(FileDelta {
                member: Member::new(manifest, names),
                from: entry.from.clone(),
                to: entry.to.clone(),
            });
        }
        for (path, before) in &before {
            let manifest = relative(path, scratch)?;
            for (name, to) in after.get(path).into_iter().flatten() {
                if let Some(from) = before.get(name)
                    && from != to
                {
                    moved.push(FileDelta {
                        member: Member::new(manifest.clone(), BTreeSet::from([name.clone()])),
                        from: from.clone(),
                        to: to.clone(),
                    });
                }
            }
        }
        let mut stage = config.prepare.stage.clone();
        stage.extend(declared_step_writes(&config));
        Ok(Self {
            written,
            stage,
            moved,
            problems,
        })
    }
}

/// Infer only the target prerelease mode (`Tag` or `Promote`) for packages
/// whose merge-base config omits `prerelease`, based on the prerelease tag
/// change between the merge-base manifest and HEAD.
///
/// Numeric versions, candidate counts, changelogs, pins, templates, and
/// lockfiles are still recomputed strictly from the merge-base tree.
fn infer_prerelease_overrides(config: &Config, replay_root: &Path, head_root: &Path) -> Overrides {
    let mut per_package = BTreeMap::new();
    for spec in &config.packages {
        if spec.marker || spec.prerelease.is_some() {
            continue;
        }
        let (Ok(base_cur), Ok(head_cur)) = (
            spec.current(config, replay_root),
            spec.current(config, head_root),
        ) else {
            continue;
        };
        if base_cur.version == head_cur.version {
            continue;
        }
        let (Ok(base_ver), Ok(head_ver)) = (
            Version::parse(&base_cur.version),
            Version::parse(&head_cur.version),
        ) else {
            continue;
        };
        let base_is_pre = !bump::unreleased(&base_cur.version) && !base_ver.pre.is_empty();
        if base_is_pre && head_ver.pre.is_empty() {
            per_package.insert(spec.name.clone(), PrereleaseIntent::Promote);
        } else if !head_ver.pre.is_empty()
            && let Some(head_tag) = bump::current_prerelease(&head_cur.version)
            && Some(&head_tag) != bump::current_prerelease(&base_cur.version).as_ref()
        {
            per_package.insert(spec.name.clone(), PrereleaseIntent::Tag(head_tag));
        }
    }
    Overrides {
        per_package,
        default: None,
    }
}

/// Every `writes` path declared on steps attached to `version` or to a
/// package's Lockfile block at the merge-base.
fn declared_step_writes(config: &Config) -> Vec<String> {
    let mut step_names = BTreeSet::new();
    for name in &config.at.version {
        step_names.insert(name.as_str());
    }
    for package in &config.packages {
        for name in &package.at.version {
            step_names.insert(name.as_str());
        }
        if let Some(name) = package.lockfile_step(config) {
            step_names.insert(name);
        }
    }
    step_names
        .into_iter()
        .filter_map(|name| config.steps.get(name))
        .flat_map(|step| step.writes.iter().cloned())
        .collect()
}

/// Each planned `Cargo.toml` in the scratch tree whose working tree copy has
/// a `Cargo.lock`, either at its own workspace or in an excluded workspace that
/// path-depends on its crates: only there can workspace inheritance move a
/// locked version.
fn cargo_manifests(plan: &[PlanEntry], scratch: &Path, workdir: &Path) -> Result<Vec<PathBuf>> {
    let mut manifests = Vec::new();
    for entry in plan {
        if entry.path.file_name().and_then(|name| name.to_str()) != Some("Cargo.toml") {
            continue;
        }
        let worktree = workdir.join(relative(&entry.path, scratch)?);
        let has_own_lock = detect::owner(&worktree).is_some_and(|owner| owner.lockfile.is_some());
        let has_excluded_lock = !has_own_lock && {
            let mut names = BTreeSet::from([entry.name.clone()]);
            names.extend(lockfile::declared_name(&entry.path));
            if let Ok(versions) = members::versions(&entry.path) {
                names.extend(versions.into_keys());
            }
            !detect::excluded_cargo_owners(&worktree, &names).is_empty()
        };
        if has_own_lock || has_excluded_lock {
            manifests.push(entry.path.clone());
        }
    }
    Ok(manifests)
}

/// Every workspace member's version, per planned cargo manifest.
fn cargo_versions(manifests: &[PathBuf]) -> Result<BTreeMap<PathBuf, BTreeMap<String, String>>> {
    manifests
        .iter()
        .map(|manifest| {
            members::versions(manifest)
                .with_context(|| format!("workspace members of {}", manifest.display()))
                .map(|versions| (manifest.clone(), versions))
        })
        .collect()
}

/// The served files, relative to the working tree. Each one that differs
/// from its render is added to `problems`. The render uses the versions on
/// HEAD.
fn served(
    root: &Path,
    head: &Config,
    workdir: &Path,
    problems: &mut Vec<String>,
) -> Result<BTreeSet<String>> {
    if !templates::any(root, &head.templates)? {
        return Ok(BTreeSet::new());
    }
    let versions = release::served_versions(root, head, &[]);
    for drift in templates::drift(root, &head.templates, &head.pins, &versions)? {
        problems.push(format!(
            "{}: differs from what {} renders",
            drift.target.display(),
            drift.template.display()
        ));
    }
    templates::plan(root, &head.templates, &head.pins, &versions)?
        .iter()
        .map(|path| relative(path, workdir))
        .collect()
}
