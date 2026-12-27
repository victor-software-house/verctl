//! Execution engine for declarative steps (`steps`, `at`, `ecosystems`, and
//! per-package block overrides).
//!
//! Every step receives `VERCTL_PLAN`, pointing to a temporary JSON plan file,
//! with all GitHub and registry credentials stripped. Package-scoped steps
//! also receive `VERCTL_PACKAGE`, `VERCTL_VERSION`, `VERCTL_PREVIOUS_VERSION`,
//! `VERCTL_TAG`, and `VERCTL_RELEASE_COMMIT` when known.
//!
//! Steps with [`WritePolicy::Enforced`] snapshot tracked and non-ignored
//! untracked files before and after execution so any repository-visible path
//! created, modified, or deleted outside `writes` fails the run and names both
//! the file and the step.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bok::{EnumStr, With};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use verctl_core::config::StepSpec;
use verctl_core::lockfile::{self, Kind, Lockfile, Member};
use verctl_core::process::{self, ExitFailure};
use verctl_git as git;

/// Environment variable pointing to the JSON plan file passed to every step.
pub const PLAN_ENV: &str = "VERCTL_PLAN";
/// Environment variable naming the package for a package-scoped step.
pub const PACKAGE_ENV: &str = "VERCTL_PACKAGE";
/// Environment variable carrying the package's target version.
pub const VERSION_ENV: &str = "VERCTL_VERSION";
/// Environment variable carrying the package's previous version when bumped.
pub const PREVIOUS_VERSION_ENV: &str = "VERCTL_PREVIOUS_VERSION";
/// Environment variable carrying the package's release tag when known.
pub const TAG_ENV: &str = "VERCTL_TAG";
/// Environment variable carrying the release commit SHA when known.
pub const RELEASE_COMMIT_ENV: &str = "VERCTL_RELEASE_COMMIT";

/// How long one step or postcondition check may run.
pub const STEP_TIMEOUT: Duration = Duration::from_mins(10);

/// Serialized JSON plan written to [`PLAN_ENV`] for step consumption.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct StepPlan {
    /// Packages participating in this run.
    pub packages: Vec<StepPlanPackage>,
}

impl StepPlan {
    /// Construct a new plan from its package entries.
    #[must_use]
    pub const fn new(packages: Vec<StepPlanPackage>) -> Self {
        Self { packages }
    }
}

/// One package entry inside [`StepPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, With)]
#[non_exhaustive]
pub struct StepPlanPackage {
    /// Package name from `.config/ver.toml`.
    pub name: String,
    /// Target version on HEAD or after version bumps.
    pub version: String,
    /// Previous version before a bump, when running during `verctl version`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    /// Manifest path relative to the repository root, using `/` separators.
    pub path: String,
    /// Release tag naming this package, when resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Commit SHA being released, when resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

impl StepPlanPackage {
    /// Construct a package entry with required identity fields and empty
    /// optional release metadata.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        path: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            previous_version: None,
            path: path.into(),
            tag: None,
            commit: None,
        }
    }
}

/// Package-scoped metadata exported through `VERCTL_*` variables to a step.
#[derive(Debug, Clone, Default, PartialEq, Eq, With)]
#[bok(const_fn)]
#[non_exhaustive]
pub struct StepTarget<'a> {
    /// Package name (`VERCTL_PACKAGE`).
    pub package: &'a str,
    /// Target version (`VERCTL_VERSION`).
    pub version: &'a str,
    /// Previous version before a bump (`VERCTL_PREVIOUS_VERSION`).
    pub previous_version: Option<&'a str>,
    /// Release tag (`VERCTL_TAG`).
    pub tag: Option<&'a str>,
    /// Release commit SHA (`VERCTL_RELEASE_COMMIT`).
    pub commit: Option<&'a str>,
}

impl<'a> StepTarget<'a> {
    /// Construct a package target with required name and version.
    #[must_use]
    pub const fn new(package: &'a str, version: &'a str) -> Self {
        Self {
            package,
            version,
            previous_version: None,
            tag: None,
            commit: None,
        }
    }
}

/// Whether a step actually ran or was skipped because its `check` exited zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, EnumStr)]
#[bok(rename_all = "kebab-case", copy)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum StepOutcome {
    /// The step command executed and exited zero.
    Ran,
    /// The step's `check` exited zero, so the step was skipped.
    Already,
}

impl StepOutcome {
    /// Short label used in human reports (`ran` or `already`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.as_str()
    }
}

/// One executed or skipped step reported by a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct StepRow {
    /// Declared step name under `steps`.
    pub name: String,
    /// Package name when the step ran per package; `None` for run-wide steps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Lifecycle point (`version`, `verify`, `publish`, `released`,
    /// `lockfile`).
    pub point: String,
    /// Whether the step ran or was already complete.
    pub outcome: StepOutcome,
}

impl StepRow {
    /// Construct a step report row.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        package: Option<String>,
        point: impl Into<String>,
        outcome: StepOutcome,
    ) -> Self {
        Self {
            name: name.into(),
            package,
            point: point.into(),
            outcome,
        }
    }
}

/// Whether working-tree modifications made by a step are checked against
/// `step.writes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePolicy {
    /// Reject any created, modified, or deleted repository-visible path
    /// (tracked or non-ignored untracked file) not listed in `writes`, and
    /// fail closed when `root` is not inside a git repository. Gitignored
    /// build caches (such as `target/` or `node_modules/`) stay excluded so
    /// test and build steps can run without false positives.
    Enforced,
    /// Do not inspect the working tree after the step runs.
    Unchecked,
}

/// Serialize `plan` to a temporary JSON file whose path is exported via
/// [`PLAN_ENV`].
///
/// The file stays on disk until the returned [`NamedTempFile`] is dropped.
///
/// # Errors
///
/// Returns an error when creating or writing the temporary file fails.
pub fn write_plan_file(plan: &StepPlan) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new().context("create step plan file")?;
    let body = serde_json::to_vec_pretty(plan).context("serialize step plan")?;
    file.write_all(&body).context("write step plan file")?;
    file.flush().context("flush step plan file")?;
    Ok(file)
}

/// Build the `VERCTL_*` environment variables passed to a step command.
#[must_use]
pub fn build_env<'a>(
    plan_path: &'a str,
    target: Option<&'a StepTarget<'a>>,
) -> Vec<(&'static str, &'a str)> {
    let mut env = vec![(PLAN_ENV, plan_path)];
    if let Some(target) = target {
        env.push((PACKAGE_ENV, target.package));
        env.push((VERSION_ENV, target.version));
        if let Some(previous) = target.previous_version {
            env.push((PREVIOUS_VERSION_ENV, previous));
        }
        if let Some(tag) = target.tag {
            env.push((TAG_ENV, tag));
        }
        if let Some(commit) = target.commit {
            env.push((RELEASE_COMMIT_ENV, commit));
        }
    }
    env
}

/// Execute `step` in `root` with `VERCTL_*` environment variables and optional
/// `writes` enforcement.
///
/// Returns the sorted repository-relative paths changed by the step when
/// [`WritePolicy::Enforced`] is active (empty under
/// [`WritePolicy::Unchecked`]).
///
/// # Errors
///
/// Returns an error when the step command fails, times out, or modifies any
/// path outside `step.writes` under [`WritePolicy::Enforced`].
pub fn run_step(
    root: &Path,
    name: &str,
    step: &StepSpec,
    plan_path: &Path,
    target: Option<&StepTarget<'_>>,
    writes: WritePolicy,
) -> Result<Vec<String>> {
    let before = match writes {
        WritePolicy::Enforced => {
            ensure!(
                git::is_repository(root),
                "step {name:?} requires a git repository to enforce writes"
            );
            Some(snapshot_dirty(root)?)
        }
        WritePolicy::Unchecked => None,
    };
    let plan_str = plan_path.to_string_lossy();
    let env = build_env(plan_str.as_ref(), target);
    let argv = step.argv();
    process::run_inherit_in_env(&argv, Some(root), &env, STEP_TIMEOUT)
        .with_context(|| format!("step {name:?} failed"))?;
    let Some(before) = before else {
        return Ok(Vec::new());
    };
    let after = snapshot_dirty(root)?;
    let changed = diff_snapshots(&before, &after);
    let unexpected: Vec<&str> = changed
        .iter()
        .filter(|path| !allows_write(&step.writes, path))
        .map(String::as_str)
        .collect();
    if !unexpected.is_empty() {
        if step.writes.is_empty() {
            bail!(
                "step {name:?} changed undeclared paths (it declares no writes): {}",
                unexpected.join(", ")
            );
        }
        bail!(
            "step {name:?} changed undeclared paths (allowed writes: {}): {}",
            step.writes.join(", "),
            unexpected.join(", ")
        );
    }
    Ok(changed)
}

/// Run a `released` step after evaluating its required `check` postcondition.
///
/// If `step.check` exits zero, the step is skipped and [`StepOutcome::Already`]
/// is returned. If `step.check` exits non-zero, `step` runs and
/// [`StepOutcome::Ran`] is returned. Spawn or timeout failures on `check`
/// propagate as errors instead of running the step.
///
/// # Errors
///
/// Returns an error when `step.check` is absent, cannot be spawned, or times
/// out, or when executing the step itself fails.
pub fn run_released_step(
    root: &Path,
    name: &str,
    step: &StepSpec,
    plan_path: &Path,
    target: Option<&StepTarget<'_>>,
) -> Result<StepOutcome> {
    let Some(check_argv) = step.check.as_deref() else {
        bail!("released step {name:?} declares no check command");
    };
    let plan_str = plan_path.to_string_lossy();
    let env = build_env(plan_str.as_ref(), target);
    match process::run_in(check_argv, root, &env, STEP_TIMEOUT) {
        Ok(_) => return Ok(StepOutcome::Already),
        Err(error) if error.downcast_ref::<ExitFailure>().is_some() => {}
        Err(error) => {
            return Err(error).with_context(|| format!("check for released step {name:?} failed"));
        }
    }
    run_step(root, name, step, plan_path, target, WritePolicy::Unchecked)?;
    Ok(StepOutcome::Ran)
}

/// Verify that every parsed lockfile listed in `step.writes` matches
/// `target_version` for `package` after a Lockfile step exits zero.
///
/// # Errors
///
/// Returns an error naming the lockfile when it cannot be read or parsed, or
/// when a workspace member entry matching `package` still records a different
/// version than `target_version`.
pub fn verify_lockfile_step(
    root: &Path,
    name: &str,
    step: &StepSpec,
    package: &str,
    manifest: &Path,
    target_version: &str,
) -> Result<()> {
    let manifest_canonical = manifest
        .canonicalize()
        .unwrap_or_else(|_| manifest.to_path_buf());
    let mut names = BTreeSet::from([package.to_owned()]);
    names.extend(lockfile::declared_name(&manifest_canonical));
    let member = Member::new(manifest_canonical, names);
    for write in &step.writes {
        let lock_path = root.join(write);
        let Some(Kind::Parsed(format)) = lockfile::kind(&lock_path) else {
            continue;
        };
        if !lock_path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&lock_path)
            .with_context(|| format!("read lockfile {write} after step {name:?}"))?;
        let parsed = Lockfile::parse(format, &text)
            .with_context(|| format!("parse lockfile {write} after step {name:?}"))?;
        let lock_dir = lock_path
            .parent()
            .unwrap_or(root)
            .canonicalize()
            .unwrap_or_else(|_| lock_path.parent().unwrap_or(root).to_path_buf());
        for entry in parsed.members() {
            if !member.records(format, &lock_dir, &entry.name, &entry.label) {
                continue;
            }
            if !entry.follows_version(format) {
                continue;
            }
            if entry.version.as_deref() != Some(target_version) {
                let actual = entry.version.as_deref().unwrap_or("no version");
                bail!(
                    "lockfile step {name:?} exited zero, but {write} still records `{}` at {actual} instead of {target_version}",
                    entry.label
                );
            }
        }
    }
    Ok(())
}

/// Fingerprint of dirty working-tree files under `root`: `Some(sha256)` for
/// existing files, `None` for tracked deletions.
type DirtySnapshot = BTreeMap<String, Option<[u8; 32]>>;

fn snapshot_dirty(root: &Path) -> Result<DirtySnapshot> {
    let dirty = git::dirty_paths(root)?;
    let mut snapshot = BTreeMap::new();
    for rel in dirty {
        let abs = root.join(&rel);
        let digest = if abs.is_file() {
            let bytes = fs::read(&abs).with_context(|| format!("read {}", abs.display()))?;
            Some(Sha256::digest(&bytes).into())
        } else {
            None
        };
        snapshot.insert(rel, digest);
    }
    Ok(snapshot)
}

/// Paths whose presence or content digest changed between `before` and `after`.
fn diff_snapshots(before: &DirtySnapshot, after: &DirtySnapshot) -> Vec<String> {
    let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .cloned()
        .collect()
}

/// Whether `rel` matches any entry in `writes` either directly (ignoring a
/// leading `./`) or as a stage glob.
fn allows_write(writes: &[String], rel: &str) -> bool {
    let norm_rel = rel.strip_prefix("./").unwrap_or(rel);
    writes.iter().any(|allowed| {
        let norm_allowed = allowed.strip_prefix("./").unwrap_or(allowed);
        norm_allowed == norm_rel || git::matches_stage(norm_allowed, norm_rel)
    })
}

#[cfg(test)]
mod tests;
