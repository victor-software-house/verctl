//! Defer existing `trustpub_only = true` crates to OIDC CI during local
//! `release --new` / `release bootstrap` runs without a trusted-publishing
//! token, and manage staged draft Releases.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use verctl_core::registry_token::{NewCrates, RegistryToken};
use verctl_github as github;
use verctl_registry::{self as registry, Check, PublishAccess};

use super::{
    Entry, Outcome, Scope,
    assets::{Completion, DeclaredAssets, ReleaseHandle, TagRelease, finish_releases},
    burst::CrateSlot,
};
use crate::{
    publisher::Upload,
    registry_check::{Proof, ProofRow},
};

/// Row note for an existing crate enforcing `trustpub_only` that a local
/// token-only bootstrap run leaves for OIDC CI.
pub(super) const DEFERRED_OIDC: &str = "deferred to OIDC (trustpub_only)";

fn deferred_trustpub_only_crate(
    upload: &Upload,
    registry_token: Option<&RegistryToken>,
    new_crates: &NewCrates,
    api: &str,
) -> Result<Option<String>> {
    match &upload.check {
        Check::CratesIo { name }
            if new_crates.is_on()
                && !registry_token.is_none_or(RegistryToken::has_trusted_publishing) =>
        {
            Ok(
                (registry::crates_io_trustpub_only(api, name)? == Some(PublishAccess::TrustedOnly))
                    .then(|| name.clone()),
            )
        }
        Check::CratesIo { name: _ }
        | Check::Npm {
            registry: _,
            name: _,
        }
        | Check::Query { argv: _, dir: _ }
        | Check::Unchecked => Ok(None),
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
    pub(super) github_token: Option<&'a str>,
    pub(super) crates_io: registry::CratesIo<'a>,
    pub(super) new_crates: &'a NewCrates,
}

impl<'a> UploadPolicy<'a> {
    pub(super) fn token_for(&self, check: &Check) -> Option<&'a str> {
        check.bearer_token(
            self.registry_token.map(|tok| tok.env().1),
            self.github_token,
        )
    }
}

fn crate_or_package_name(upload: &Upload) -> String {
    match &upload.check {
        Check::CratesIo { name } | Check::Npm { registry: _, name } => name.clone(),
        Check::Query { argv: _, dir: _ } | Check::Unchecked => upload.name.clone(),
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
    let token = policy.token_for(&upload.check);
    let already_listed = !matches!(&upload.check, Check::Unchecked)
        && upload
            .check
            .lists_with_token(policy.crates_io.index, &upload.version, query_env, token)
            .with_context(|| coord.to_owned())?;
    match (
        already_listed,
        upload
            .workspace_deps
            .iter()
            .any(|dep| deferred.contains(dep)),
        slot,
    ) {
        (true, _, _) => Ok(UploadAction::AlreadyListed),
        (false, true, _) => Ok(UploadAction::DeferToOidc(crate_or_package_name(upload))),
        (false, false, CrateSlot::Update) => Ok(deferred_trustpub_only_crate(
            upload,
            policy.registry_token,
            policy.new_crates,
            policy.crates_io.api,
        )?
        .map_or(UploadAction::Publish, UploadAction::DeferToOidc)),
        (false, false, CrateSlot::New) => Ok(UploadAction::Publish),
    }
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
                Check::CratesIo { name } => {
                    !blocked.contains(name)
                        && !upload
                            .workspace_deps
                            .iter()
                            .any(|dep| blocked.contains(dep))
                }
                Check::Npm {
                    registry: _,
                    name: _,
                }
                | Check::Query { argv: _, dir: _ }
                | Check::Unchecked => false,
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

/// Staged draft Releases and proof rows returned by
/// [`stage_drafts_for_bootstrap`].
pub(super) struct StagedDrafts {
    pub(super) releases: Vec<String>,
    pub(super) warnings: Vec<String>,
    pub(super) awaiting_bootstrap: Vec<String>,
    pub(super) proof: Vec<ProofRow>,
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
    proof: &Proof,
) -> Result<StagedDrafts> {
    let (releases, warnings) = collect_drafts(session.token, session.repo, drafts, owed)?;
    let awaiting_bootstrap = proof.missing_crates();
    let proof_rows = proof.rows_after(&awaiting_bootstrap, &awaiting_bootstrap);
    Ok(StagedDrafts {
        releases,
        warnings,
        awaiting_bootstrap,
        proof: proof_rows,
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
