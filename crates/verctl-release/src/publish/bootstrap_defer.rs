//! Defer existing `trustpub_only = true` crates to OIDC CI during local
//! `release --new` / `release bootstrap` runs without a trusted-publishing
//! token, and manage staged draft Releases.

use anyhow::{Context, Result};
use verctl_core::registry_token::{NewCrates, RegistryToken};
use verctl_github as github;
use verctl_registry::{self as registry, PublishAccess};

use super::assets::{Completion, DeclaredAssets, ReleaseHandle, TagRelease, finish_releases};
use super::burst::CrateSlot;
use super::{Exemption, Outcome, Row, Run, Summary};
use crate::pending;
use crate::publisher::Upload;
use crate::registry_check::Proof;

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

/// Inspect whether `upload` is already listed, must be deferred to OIDC CI
/// because it targets an existing `trustpub_only` crate without an OIDC token
/// (or transitively depends on a deferred workspace crate), or should be
/// uploaded now.
#[expect(
    clippy::too_many_arguments,
    reason = "checks registry listing and transitive deferral using the per-upload context"
)]
pub(super) fn upload_action(
    upload: &Upload,
    coord: &str,
    slot: CrateSlot,
    env: Option<(&str, &str)>,
    registry_token: Option<&RegistryToken>,
    crates_io: registry::CratesIo<'_>,
    new_crates: &NewCrates,
    deferred: &[String],
) -> Result<UploadAction> {
    let already_listed = !matches!(&upload.check, registry::Check::Unchecked)
        && upload
            .check
            .lists(crates_io.index, &upload.version, env.as_slice())
            .with_context(|| coord.to_owned())?;
    if already_listed {
        return Ok(UploadAction::AlreadyListed);
    }
    if upload
        .workspace_deps
        .iter()
        .any(|dep| deferred.contains(dep))
    {
        let name = match &upload.check {
            registry::Check::CratesIo { name } => name.clone(),
            registry::Check::Query { argv: _, dir: _ } | registry::Check::Unchecked => {
                upload.name.clone()
            }
        };
        return Ok(UploadAction::DeferToOidc(name));
    }
    if matches!(slot, CrateSlot::Update)
        && let Some(name) =
            deferred_trustpub_only_crate(upload, registry_token, new_crates, crates_io.api)?
    {
        return Ok(UploadAction::DeferToOidc(name));
    }
    Ok(UploadAction::Publish)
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

/// Report the staged draft Releases without publishing any crate or creating
/// any tag, so the operator can run `verctl release bootstrap` locally and
/// finalize the exact same mutable draft into the one immutable Release.
#[expect(
    clippy::too_many_arguments,
    reason = "collects the release context fields into the final staged Run report"
)]
pub(super) fn stage_drafts_for_bootstrap(
    token: &str,
    repo: &github::Repo,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
    already: Vec<Row>,
    allowed: Vec<Exemption>,
    shortfalls: Vec<pending::Shortfall>,
    proof: &Proof,
) -> Result<Run> {
    let (releases, warnings) = collect_drafts(token, repo, drafts, owed)?;
    let awaiting_bootstrap = proof.missing_crates();
    let proof_rows = proof.rows_after(&awaiting_bootstrap, &awaiting_bootstrap);
    Ok(Run {
        outcome: Outcome::AwaitingBootstrap,
        published: Summary {
            packages: already,
            releases,
        },
        allowed,
        shortfalls,
        warnings,
        proof: proof_rows,
        checked: None,
        created: Vec::new(),
        awaiting_bootstrap,
    })
}

/// Finalize Releases into tags when nothing was deferred, or leave draft
/// Releases open with `Outcome::DeferredToOidc` when existing `trustpub_only`
/// crates wait on OIDC CI.
#[expect(
    clippy::too_many_arguments,
    reason = "forwards release context to finish_releases or draft deferral"
)]
pub(super) fn complete_or_defer(
    token: &str,
    repo: &github::Repo,
    head: &str,
    tags: &[TagRelease],
    declared: &DeclaredAssets,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
    deferred: &[String],
) -> Result<(Outcome, Completion)> {
    if deferred.is_empty() {
        Ok((
            Outcome::Released,
            finish_releases(token, repo, head, tags, declared, drafts, owed)?,
        ))
    } else {
        Ok((
            Outcome::DeferredToOidc,
            leave_drafts_for_oidc(token, repo, drafts, owed, deferred)?,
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
