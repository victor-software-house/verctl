//! Defer existing `trustpub_only = true` crates to OIDC CI during local
//! `release --new` / `release bootstrap` runs without a trusted-publishing
//! token, and manage staged draft Releases.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use verctl_core::registry_token::{NewCrates, RegistryToken};
use verctl_github as github;
use verctl_registry::{self as registry, PublishAccess};

use super::assets::{Completion, DeclaredAssets, ReleaseHandle, TagRelease, finish_releases};
use super::burst::CrateSlot;
use super::{Entry, Exemption, Outcome, Row, Run, Scope, Summary};
use crate::pending;
use crate::publisher::Upload;
use crate::registry_check::Proof;
use crate::steps::StepRow;

/// Row note for an existing crate enforcing `trustpub_only` that a local
/// token-only bootstrap run leaves for OIDC CI.
pub(super) const DEFERRED_OIDC: &str = "deferred to OIDC (trustpub_only)";

fn deferred_trustpub_only_crate(
    upload: &Upload,
    registry_token: Option<&RegistryToken>,
    new_crates: &NewCrates,
    api: &str,
) -> Result<Option<String>> {
    if !new_crates.is_on() || registry_token.is_none_or(RegistryToken::has_trusted_publishing) {
        return Ok(None);
    }
    let registry::Check::CratesIo { name } = &upload.check else {
        return Ok(None);
    };
    if registry::crates_io_trustpub_only(api, name)? == Some(PublishAccess::TrustedOnly) {
        Ok(Some(name.clone()))
    } else {
        Ok(None)
    }
}

/// What [`super::upload::run_uploads`] should do for a single upload after
/// checking registry listing and `trustpub_only` deferral.
pub(super) enum UploadAction {
    AlreadyListed,
    DeferToOidc(String),
    Publish,
}

/// Shared run-wide credentials and deferral inputs for [`upload_action`].
pub(super) struct UploadPolicy<'a> {
    pub(super) registry_token: Option<&'a RegistryToken>,
    pub(super) crates_io: registry::CratesIo<'a>,
    pub(super) new_crates: &'a NewCrates,
}

fn crate_or_package_name(upload: &Upload) -> String {
    match &upload.check {
        registry::Check::CratesIo { name } | registry::Check::Npm { registry: _, name } => {
            name.clone()
        }
        registry::Check::Query { argv: _, dir: _ } | registry::Check::Unchecked => {
            upload.name.clone()
        }
    }
}

/// Inspect whether `upload` is already listed, must be deferred to OIDC CI
/// because it targets an existing `trustpub_only` crate without an OIDC token
/// (or transitively depends on a deferred workspace crate), or should be
/// uploaded now.
pub(super) fn upload_action(
    upload: &Upload,
    coord: &str,
    slot: CrateSlot,
    query_env: &[(&str, &str)],
    policy: &UploadPolicy<'_>,
    deferred: &[String],
) -> Result<UploadAction> {
    let token = policy.registry_token.map(|tok| tok.env().1);
    let already_listed = !matches!(&upload.check, registry::Check::Unchecked)
        && upload
            .check
            .lists_with_token(policy.crates_io.index, &upload.version, query_env, token)
            .with_context(|| coord.to_owned())?;
    if already_listed {
        return Ok(UploadAction::AlreadyListed);
    }
    if upload
        .workspace_deps
        .iter()
        .any(|dep| deferred.contains(dep))
    {
        return Ok(UploadAction::DeferToOidc(crate_or_package_name(upload)));
    }
    if matches!(slot, CrateSlot::Update)
        && let Some(name) = deferred_trustpub_only_crate(
            upload,
            policy.registry_token,
            policy.new_crates,
            policy.crates_io.api,
        )?
    {
        return Ok(UploadAction::DeferToOidc(name));
    }
    Ok(UploadAction::Publish)
}

/// Select the crates.io uploads that `--stage-missing` can publish via OIDC
/// before stopping with [`Outcome::AwaitingBootstrap`].
///
/// Only runs when `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set and
/// `--releases-only` is unset. Walks `uploads` in publish order and keeps
/// every crates.io upload whose crate is neither missing from crates.io nor
/// transitively dependent on a missing or skipped crate. Any non-crates.io
/// upload or blocked crate is excluded so partial staging never publishes
/// non-crates.io packages or fails on an unpublished sibling dependency.
pub(super) fn eligible_stage_uploads<'a>(
    uploads: &[(&'a Entry, Vec<Upload>)],
    missing: &[String],
    registry_token: Option<&RegistryToken>,
    scope: &Scope,
) -> Vec<(&'a Entry, Vec<Upload>)> {
    if scope.releases_only || !registry_token.is_some_and(RegistryToken::has_trusted_publishing) {
        return Vec::new();
    }
    let mut blocked: BTreeSet<String> = missing.iter().cloned().collect();
    let mut eligible = Vec::new();
    for (entry, runs) in uploads {
        if entry.argv.is_empty() {
            blocked.insert(entry.name.clone());
            continue;
        }
        let mut kept = Vec::new();
        for upload in runs {
            let is_eligible = match &upload.check {
                registry::Check::CratesIo { name } => {
                    !blocked.contains(name)
                        && !upload
                            .workspace_deps
                            .iter()
                            .any(|dep| blocked.contains(dep))
                }
                registry::Check::Npm {
                    registry: _,
                    name: _,
                }
                | registry::Check::Query { argv: _, dir: _ }
                | registry::Check::Unchecked => false,
            };
            if is_eligible {
                kept.push(upload.clone());
            } else {
                blocked.insert(crate_or_package_name(upload));
            }
        }
        if !kept.is_empty() {
            eligible.push((*entry, kept));
        }
    }
    eligible
}

/// Shared GitHub Release context for draft staging and tag finalization.
pub(super) struct DraftSession<'a> {
    pub(super) token: &'a str,
    pub(super) repo: &'a github::Repo,
    pub(super) head: &'a str,
    pub(super) tags: &'a [TagRelease],
    pub(super) declared: &'a DeclaredAssets,
}

/// Report fields collected before staging drafts for bootstrap.
pub(super) struct StagedReport<'a> {
    pub(super) packages: Vec<Row>,
    pub(super) allowed: Vec<Exemption>,
    pub(super) shortfalls: Vec<pending::Shortfall>,
    pub(super) warnings: Vec<String>,
    pub(super) steps: Vec<StepRow>,
    pub(super) proof: &'a Proof,
}

/// Collect each Release URL and any missing-asset warnings without publishing
/// drafts.
fn collect_drafts(
    token: &str,
    repo: &github::Repo,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
) -> Result<(Vec<String>, Vec<String>)> {
    let mut releases = Vec::with_capacity(drafts.len());
    let mut warnings = Vec::new();
    for (opened, owed) in drafts.into_iter().zip(owed) {
        let url = match opened {
            ReleaseHandle::Published { url, id: _ } => url,
            ReleaseHandle::Draft(id) => github::release_url(token, repo, id)?,
        };
        if !owed.is_empty() {
            warnings.push(format!("draft {url} lacks {}", owed.join(", ")));
        }
        releases.push(url);
    }
    Ok((releases, warnings))
}

/// Report the staged draft Releases without creating any tag, preserving any
/// eligible existing crates.io prerequisites published via OIDC so the
/// operator can run `verctl release bootstrap` locally and finalize the exact
/// same mutable draft into the one immutable Release.
pub(super) fn stage_drafts_for_bootstrap(
    session: &DraftSession<'_>,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
    report: StagedReport<'_>,
) -> Result<Run> {
    let (releases, mut warnings) = collect_drafts(session.token, session.repo, drafts, owed)?;
    warnings.extend(report.warnings);
    let awaiting_bootstrap = report.proof.missing_crates();
    let proof_rows = report
        .proof
        .rows_after(&awaiting_bootstrap, &awaiting_bootstrap);
    Ok(Run {
        outcome: Outcome::AwaitingBootstrap,
        published: Summary {
            packages: report.packages,
            releases,
        },
        allowed: report.allowed,
        shortfalls: report.shortfalls,
        warnings,
        proof: proof_rows,
        checked: None,
        created: Vec::new(),
        awaiting_bootstrap,
        steps: report.steps,
    })
}

/// Finalize Releases into tags when nothing was deferred, or leave draft
/// Releases open with `Outcome::DeferredToOidc` when existing `trustpub_only`
/// crates wait on OIDC CI.
pub(super) fn complete_or_defer(
    session: &DraftSession<'_>,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
    deferred: &[String],
) -> Result<(Outcome, Completion)> {
    if deferred.is_empty() {
        Ok((
            Outcome::Released,
            finish_releases(
                session.token,
                session.repo,
                session.head,
                session.tags,
                session.declared,
                drafts,
                owed,
            )?,
        ))
    } else {
        Ok((
            Outcome::DeferredToOidc,
            leave_drafts_for_oidc(session.token, session.repo, drafts, owed, deferred)?,
        ))
    }
}

/// Keep draft Releases unpublished when existing `trustpub_only` crates were
/// deferred to OIDC CI, returning the draft URLs and warnings naming the
/// deferred crates.
fn leave_drafts_for_oidc(
    token: &str,
    repo: &github::Repo,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
    deferred: &[String],
) -> Result<Completion> {
    let (releases, mut warnings) = collect_drafts(token, repo, drafts, owed)?;
    warnings.push(format!(
        "left draft Release unpublished because {} enforce trustpub_only on crates.io and require OIDC trusted publishing; rerun the release workflow in CI to publish them and finalize the tag",
        deferred.join(", ")
    ));
    Ok(Completion { releases, warnings })
}
