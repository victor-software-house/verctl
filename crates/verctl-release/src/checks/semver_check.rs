//! Check each crates.io crate's public API at the release type its pending
//! release allows.
//!
//! A release is a patch by default, and a real API break bumps the minor.
//! A crate whose next release is a patch must keep its public API intact.
//! For each eligible crate, `semver` builds locked rustdoc JSON for both the
//! current tree and the baseline release git tag, then runs
//! `cargo semver-checks --release-type minor` offline on the two files.
//! A crate whose next release bumps the minor may break its API, so `semver`
//! skips it.
//!
//! The rule covers 0.x only.
//! At 1.0 a break needs a major release.
//! Reaching 1.0 is an operator decision that revisits the rule, so a crate at
//! 1.0 or later fails the run.
//!
//! A crate that cargo-semver-checks cannot check gets no row.
//! That covers a crate with no library target and a proc-macro.
//! The 1.0 rule is about API breaks, so it does not apply to such a crate.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use semver::Version;
use serde::Serialize;
use tempfile::TempDir;
use toml_edit::DocumentMut;
use verctl_core::config::Config;
use verctl_core::fragment::{Bump, Fragment};
use verctl_core::process;
use verctl_git::{self as git, FetchDefault};
use verctl_registry::{self as registry, Check};

use crate::{publish, publisher, release};

mod rustdoc;

use rustdoc::{
    BaselineTree, WorkspaceMetadata, build_rustdoc_json, diff_argv, first_line,
    locate_baseline_manifest, resolve_crate, sanitize_tag,
};
#[cfg(test)]
use rustdoc::{
    CrateBuildSpec, LockfileMode, cargo_doc_argv, heuristic_features, resolve_rustdoc_build,
    rustdoc_json_path, workspace_from_cargo,
};

/// How long one rustdoc build or semver diff may run.
pub const CHECK_TIMEOUT: Duration = Duration::from_mins(30);

/// What `semver` decided for one crate.
///
/// Not `#[non_exhaustive]`: the binary prints a label for every variant, and
/// an exhaustive match makes a new variant fail the build until it has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    /// Checked with `--release-type minor`, and no lint failed.
    Passed,
    /// Checked with `--release-type minor`, and a lint failed.
    Failed,
    /// A pending fragment bumps the package's minor or major.
    MinorPending,
    /// The package's release is a patch that a `patch!` fragment marks. Either
    /// the fragment is pending, or the Version PR consumed it and gave the
    /// version's CHANGELOG section the Breaking heading. The API break ships
    /// as a patch on purpose, for that release.
    BreakingPatch,
    /// The manifest's major.minor differs from the baseline's: the Version PR
    /// already moved it.
    VersionMoved,
    /// crates.io has no release to compare against.
    Unpublished,
}

/// One crate's row in the `semver` report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Row {
    /// The crate name on crates.io.
    pub name: String,
    /// The verctl package that releases it.
    pub package: String,
    /// The version in its manifest.
    pub version: String,
    /// The release it is compared against, when crates.io has one.
    pub baseline: Option<String>,
    /// What `semver` decided.
    pub decision: Decision,
}

/// One crate before its check runs.
struct Target {
    /// Its row, whose decision is final when `check` is false.
    line: Row,
    manifest: PathBuf,
    /// Whether to run the check.
    check: bool,
}

/// Check every crates.io crate whose next release is a patch, and report
/// every crate with the decision taken.
///
/// The next release of a package is a patch unless a fragment in `fragments`
/// bumps it further.
/// It is also not a patch when the major.minor in its manifest already differs
/// from the crates.io baseline.
/// Each publishing member counts a workspace package once.
/// The report leaves out any crate that `checkable` rejects.
///
/// # Errors
///
/// Returns an error when:
///
/// - The plan, a manifest, a publisher, or the crates.io index cannot be read.
/// - A crate is at 1.0 or later.
/// - Any check fails or cannot run, in which case the error lists each failed
///   crate.
pub fn run(config: &Config, root: &Path, fragments: &[Fragment]) -> Result<Vec<Row>> {
    let planned = plan(config, root, fragments)?;
    if !planned.iter().any(|target| target.check) {
        return Ok(planned.into_iter().map(|target| target.line).collect());
    }
    let mut runner = SemverRunner {
        config,
        root,
        fetch: FetchDefault::from_env(),
        current_workspaces: Vec::new(),
        baselines: BTreeMap::new(),
    };
    let mut lines = Vec::with_capacity(planned.len());
    let mut failed = Vec::new();
    for mut target in planned {
        if target.check {
            target.line.decision = match runner.check_target(&target) {
                Ok(()) => Decision::Passed,
                Err(detail) => {
                    failed.push(format!(
                        "{}@{} ({detail})",
                        target.line.name, target.line.version
                    ));
                    Decision::Failed
                }
            };
        }
        lines.push(target.line);
    }
    if !failed.is_empty() {
        bail!(
            "cargo semver-checks did not pass for {}. A failed lint is an API break in a crate whose next release is a patch: if it is intended, add a minor fragment, or bump the package by `patch!` to ship it in this patch. Any other failure is the tool's, shown above",
            failed.join(", ")
        );
    }
    Ok(lines)
}

/// Shared caches for one `verctl semver` invocation so workspace metadata and
/// baseline tag trees are loaded once per tree.
struct SemverRunner<'a> {
    config: &'a Config,
    root: &'a Path,
    fetch: FetchDefault,
    current_workspaces: Vec<WorkspaceMetadata>,
    baselines: BTreeMap<String, BaselineTree>,
}

impl SemverRunner<'_> {
    fn check_target(&mut self, target: &Target) -> Result<(), String> {
        self.check_target_inner(target)
            .map_err(|error| first_line(&format!("{error:#}")).to_owned())
    }

    fn check_target_inner(&mut self, target: &Target) -> Result<()> {
        let crate_name = &target.line.name;
        let baseline_version = target.line.baseline.as_deref().unwrap_or_default();
        let (current_target_base, current_lockfile, current_info) =
            resolve_crate(&target.manifest, crate_name, &mut self.current_workspaces)?;
        let current_target_dir = current_target_base.join("verctl-semver").join("current");
        let current_json =
            build_rustdoc_json(&current_info, current_lockfile, &current_target_dir)?;

        let tag = self
            .config
            .tags
            .render(baseline_version, Some(&target.line.package))?;
        let baseline_tree = match self.baselines.entry(tag.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let temp = TempDir::new().context("create temporary directory for baseline tag")?;
                let extracted_root =
                    git::extract_tag_tree(self.root, &tag, temp.path(), &self.fetch)?;
                let target_dir = current_target_base
                    .join("verctl-semver")
                    .join(format!("baseline-{}", sanitize_tag(&tag)));
                entry.insert(BaselineTree {
                    _temp: temp,
                    root: extracted_root,
                    target_dir,
                    workspaces: Vec::new(),
                })
            }
        };

        let baseline_manifest =
            locate_baseline_manifest(self.root, &target.manifest, &baseline_tree.root, crate_name)?;
        let (_, baseline_lockfile, baseline_info) = resolve_crate(
            &baseline_manifest,
            crate_name,
            &mut baseline_tree.workspaces,
        )?;
        let baseline_json =
            build_rustdoc_json(&baseline_info, baseline_lockfile, &baseline_tree.target_dir)?;

        let argv = diff_argv(&current_json, &baseline_json, crate_name);
        process::run_inherit(&argv, CHECK_TIMEOUT)?;
        Ok(())
    }
}

/// Resolve `crate_name` in the workspace containing `manifest`, reusing any
/// cached offline metadata whose workspace already covers `manifest`.

fn plan(config: &Config, root: &Path, fragments: &[Fragment]) -> Result<Vec<Target>> {
    let planned = publish::plan(config, root)?;
    let mut crates = Vec::new();
    for (spec, entry) in config.packages.iter().zip(&planned.packages) {
        if entry.argv.is_empty() {
            continue;
        }
        let bump = pending_bump(fragments, &entry.name);
        let pending_mark = marked_breaking(fragments, &entry.name);
        let changelog = read_changelog(&spec.changelog_path(root))?;
        for upload in publisher::uploads(config, spec, root, entry)? {
            let Check::CratesIo { name } = &upload.check else {
                continue;
            };
            if !checkable(&upload.manifest)? {
                continue;
            }
            let version = Version::parse(&upload.version)
                .with_context(|| format!("{name}: semver {:?}", upload.version))?;
            let baseline = registry::crates_io_baseline(registry::CRATES_IO_INDEX, name, &version)?;
            let breaking = if pending_mark
                || released_mark(&changelog, &entry.name, &version, baseline.as_ref())
            {
                BreakingMark::Marked
            } else {
                BreakingMark::None
            };
            let skip = skip_reason(name, bump, breaking, &version, baseline.as_ref())?;
            crates.push(Target {
                line: Row {
                    name: name.clone(),
                    package: entry.name.clone(),
                    version: upload.version.clone(),
                    baseline: baseline.as_ref().map(Version::to_string),
                    decision: skip.clone().unwrap_or(Decision::Passed),
                },
                manifest: upload.manifest,
                check: skip.is_none(),
            });
        }
    }
    Ok(crates)
}

/// Whether the package in `manifest` has a library target, as Cargo resolves
/// it: an explicit `[lib]` table, or `src/lib.rs` found by
/// [target auto-discovery] unless `package.autolib` is `false`.
///
/// [target auto-discovery]: https://doc.rust-lang.org/cargo/reference/cargo-targets.html#target-auto-discovery
fn has_library(manifest: &Path) -> Result<bool> {
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let document = raw
        .parse::<DocumentMut>()
        .with_context(|| manifest.display().to_string())?;
    if document.contains_key("lib") {
        return Ok(true);
    }
    let autolib = document
        .get("package")
        .and_then(|package| package.get("autolib"))
        .and_then(Item::as_bool)
        .unwrap_or(true);
    let dir = manifest.parent().unwrap_or_else(|| Path::new("."));
    Ok(autolib && dir.join("src").join("lib.rs").is_file())
}

/// Whether cargo-semver-checks can check the crate in `manifest`: it has a
/// library target, as [`has_library`] resolves it, that is not a
/// proc-macro. cargo-semver-checks 0.51.0 leaves out a proc-macro
/// (`is_lib_like_checkable_target`) and refuses to run with nothing left.
fn checkable(manifest: &Path) -> Result<bool> {
    if !has_library(manifest)? {
        return Ok(false);
    }
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let document = raw
        .parse::<DocumentMut>()
        .with_context(|| manifest.display().to_string())?;
    // Cargo still reads the old `proc_macro` spelling.
    let proc_macro = ["proc-macro", "proc_macro"].iter().any(|key| {
        document
            .get("lib")
            .and_then(|lib| lib.get(key))
            .and_then(Item::as_bool)
            == Some(true)
    });
    Ok(!proc_macro)
}

/// The largest bump any fragment requests for `package`, or [`Bump::None`].
fn pending_bump(fragments: &[Fragment], package: &str) -> Bump {
    fragments
        .iter()
        .flat_map(|fragment| &fragment.packages)
        .filter(|named| named.name == package)
        .map(|named| named.bump)
        .max()
        .unwrap_or(Bump::None)
}

/// The package CHANGELOG at `path`, or nothing when the file does not exist.
fn read_changelog(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(body) => Ok(body),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

/// Whether the Version PR already wrote a `patch!` release: `version` is above
/// `baseline` in the same minor, and the CHANGELOG section of some version `v`
/// with `baseline < v <= version` contains the Breaking heading.
/// The baseline is the last stable release, so the sections of a pre-release
/// train above it are all in the compared delta, and each one's mark counts.
/// The Version PR consumed the fragments, so the sections are where the mark is
/// left until a stable release at or above the train reaches crates.io and
/// becomes the baseline.
fn released_mark(
    changelog: &str,
    package: &str,
    version: &Version,
    baseline: Option<&Version>,
) -> bool {
    let heading = format!("### {}", release::BREAKING);
    let Some(baseline) = baseline else {
        return false;
    };
    if (version.major, version.minor) != (baseline.major, baseline.minor) {
        return false;
    }
    release::changelog_versions(changelog, package)
        .into_iter()
        .filter(|listed| {
            Version::parse(listed).is_ok_and(|listed| listed > *baseline && listed <= *version)
        })
        .filter_map(|listed| release::changelog_section_for(changelog, package, listed))
        .any(|section| section.lines().any(|line| line.trim() == heading))
}

/// Whether a fragment in `fragments` bumps `package` by `patch!`.
fn marked_breaking(fragments: &[Fragment], package: &str) -> bool {
    fragments
        .iter()
        .flat_map(|fragment| &fragment.packages)
        .any(|named| named.name == package && named.breaking)
}

#[derive(Clone, Copy)]
enum BreakingMark {
    None,
    Marked,
}

/// Why a crate at `version` whose package has `bump` pending, marked `patch!`
/// when `breaking` is [`BreakingMark::Marked`], is not checked against
/// `baseline`, or `None` when it is checked.
fn skip_reason(
    name: &str,
    bump: Bump,
    breaking: BreakingMark,
    version: &Version,
    baseline: Option<&Version>,
) -> Result<Option<Decision>> {
    if version.major >= 1 {
        bail!(
            "{name} is at {version}: the release-type rule covers 0.x only, and reaching 1.0 needs the rule revisited"
        );
    }
    let Some(baseline) = baseline else {
        return Ok(Some(Decision::Unpublished));
    };
    if bump >= Bump::Minor {
        return Ok(Some(Decision::MinorPending));
    }
    if matches!(breaking, BreakingMark::Marked) {
        return Ok(Some(Decision::BreakingPatch));
    }
    if (baseline.major, baseline.minor) != (version.major, version.minor) {
        return Ok(Some(Decision::VersionMoved));
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
