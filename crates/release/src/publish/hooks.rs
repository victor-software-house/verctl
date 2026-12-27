//! Pre- and post-publish repository hooks (`publish.before` and
//! `publish.after`).

use std::path::Path;

use anyhow::{Context, Result};
use bok::EnumStr;
use serde::Serialize;
use verctl_core::config::PackageSpec;
use verctl_core::process;
use verctl_core::stop::{self, Stop};
use verctl_github as github;

use super::assets::ReleaseHandle;
use super::bootstrap_defer::DraftSession;
use super::{Entry, PUBLISH_TIMEOUT, PendingRun};
use crate::publisher::Upload;

/// Environment variable that carries the JSON array of [`HookPackage`] values
/// to `publish.before` and `publish.after`.
pub const PACKAGES_ENV: &str = "VERCTL_PUBLISH_PACKAGES";

/// One resolved package passed to `publish.before` and `publish.after` through
/// [`PACKAGES_ENV`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct HookPackage {
    /// Package name from `.config/ver.toml`.
    pub name: String,
    /// Resolved version on HEAD.
    pub version: String,
    /// Manifest path relative to the repository root, with `/` separators.
    pub path: String,
    /// Resolved publisher label (for example `cargo`, `bun github`, or
    /// `release only`).
    pub publisher: String,
}

/// Which publish hook is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumStr)]
#[bok(rename_all = "lowercase", copy, no_display, no_from_str)]
enum HookPhase {
    Before,
    After,
}

impl HookPhase {
    const fn label(self) -> &'static str {
        self.as_str()
    }
}

impl HookPackage {
    pub(crate) fn new(name: String, version: String, path: &Path, publisher: String) -> Self {
        Self {
            name,
            version,
            path: path.to_string_lossy().replace('\\', "/"),
            publisher,
        }
    }
}

/// Build the resolved package payload for the pending packages on HEAD.
pub(super) fn build_packages(selected: &[(&PackageSpec, &Entry)]) -> Vec<HookPackage> {
    selected
        .iter()
        .map(|(spec, entry)| {
            HookPackage::new(
                entry.name.clone(),
                entry.version.clone(),
                &spec.path,
                entry.label.clone(),
            )
        })
        .collect()
}

/// Run `publish.before` directly with the given package payload (used by
/// npm bootstrap before packing tarballs).
pub(crate) fn run_before_hook(
    before: &[String],
    root: &Path,
    packages: &[HookPackage],
) -> Result<()> {
    run_hook(HookPhase::Before, before, root, packages)
}

/// Run `publish.before` when declared and at least one registry upload is
/// scheduled. A non-zero exit stops the run before drafts or uploads start.
pub(super) fn maybe_run_before(
    inputs: &PendingRun<'_>,
    uploads: &[(&Entry, Vec<Upload>)],
    packages: &[HookPackage],
) -> Result<()> {
    let has_uploads = uploads
        .iter()
        .any(|(entry, list)| !entry.argv.is_empty() && !list.is_empty());
    if inputs.scope.releases_only || !has_uploads {
        return Ok(());
    }
    let Some(before) = inputs.config.publish.before.as_deref() else {
        return Ok(());
    };
    run_hook(HookPhase::Before, before, inputs.root, packages)
}

/// Run `publish.after` once after every package has published and none were
/// deferred. On failure, record the stop on the draft Release so the tag stays
/// unpublished for retry.
pub(super) fn maybe_run_after(
    inputs: &PendingRun<'_>,
    session: &DraftSession<'_>,
    drafts: &[ReleaseHandle],
    deferred: &[String],
    packages: &[HookPackage],
) -> Result<()> {
    let has_published = packages
        .iter()
        .any(|package| package.publisher != "release only");
    if inputs.scope.releases_only || !deferred.is_empty() || !has_published {
        return Ok(());
    }
    let Some(after) = inputs.config.publish.after.as_deref() else {
        return Ok(());
    };
    if let Err(error) = run_hook(HookPhase::After, after, inputs.root, packages) {
        return Err(record_after_failure(session, drafts, packages, error));
    }
    Ok(())
}

/// Run a configured `publish.before` or `publish.after` argv in `root`,
/// passing the resolved packages as JSON in [`PACKAGES_ENV`] with all GitHub
/// and registry credentials stripped.
fn run_hook(
    phase: HookPhase,
    argv: &[String],
    root: &Path,
    packages: &[HookPackage],
) -> Result<()> {
    let payload = serde_json::to_string(packages).context("serialize publish hook packages")?;
    process::run_inherit_in_env(
        argv,
        Some(root),
        &[(PACKAGES_ENV, &payload)],
        PUBLISH_TIMEOUT,
    )
    .with_context(|| format!("publish.{} hook failed", phase.label()))
}

/// Record a `publish.after` failure into every remaining draft Release so
/// `status` reports why each draft stopped and every tag stays unpublished for
/// retry.
fn record_after_failure(
    session: &DraftSession<'_>,
    drafts: &[ReleaseHandle],
    packages: &[HookPackage],
    error: anyhow::Error,
) -> anyhow::Error {
    let detail = format!("{error:#}");
    let summary = detail.lines().next().unwrap_or("publish.after hook failed");
    let mut write_errors = Vec::new();
    for (tag, handle) in session.tags.iter().zip(drafts) {
        let ReleaseHandle::Draft(id) = handle else {
            continue;
        };
        let Some(package) = tag.plan.packages.first() else {
            continue;
        };
        let version = packages
            .iter()
            .find(|listed| listed.name == package.name)
            .map_or(package.version.as_str(), |listed| listed.version.as_str());
        let record = Stop::new(&package.name, version, summary, None);
        if let Err(failed) = stop::write(&tag.notes, &record).and_then(|body| {
            github::write_draft_body(session.token, session.repo, &tag.plan.tag, *id, &body)
        }) {
            write_errors.push(format!("{}: {failed:#}", tag.plan.tag));
        }
    }
    if write_errors.is_empty() {
        error
    } else {
        error.context(format!(
            "publish.after failed, and recording stop failed on {}",
            write_errors.join("; ")
        ))
    }
}
