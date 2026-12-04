use anyhow::{Result, bail};
use ctl_core::formatdoc;
use verctl_github as github;

use super::assets::{DeclaredAssets, assets_of};
use super::{Exemption, Outcome, Plan, ReleaseContext, Row, Run, Summary};
use crate::pending;
use crate::registry_check::Proof;

/// A run that found nothing to release.
pub(super) fn nothing_to_release(
    allowed: Vec<Exemption>,
    shortfalls: Vec<pending::Shortfall>,
) -> Run {
    Run {
        outcome: Outcome::NothingToRelease,
        published: Summary {
            packages: Vec::new(),
            releases: Vec::new(),
        },
        allowed,
        shortfalls,
        warnings: Vec::new(),
        proof: Vec::new(),
        checked: None,
        created: Vec::new(),
        awaiting_bootstrap: Vec::new(),
        steps: Vec::new(),
    }
}

/// What a dry run reports when the release proof failed: the packages still
/// to release and the proof's rows, with no later read, since the release
/// stops at the proof too.
pub(super) fn proof_failed(
    planned: &Plan,
    pending: pending::Plan,
    allowed: Vec<Exemption>,
    proof: &Proof,
) -> Run {
    let packages = planned
        .packages
        .iter()
        .filter(|entry| {
            pending.commits.iter().any(|commit| {
                commit
                    .packages
                    .iter()
                    .any(|package| package.name == entry.name)
            })
        })
        .map(Row::from)
        .collect();
    Run {
        outcome: Outcome::Released,
        published: Summary {
            packages,
            releases: Vec::new(),
        },
        allowed,
        shortfalls: pending.shortfalls,
        warnings: Vec::new(),
        proof: proof.rows(),
        checked: None,
        created: proof.created(),
        awaiting_bootstrap: Vec::new(),
        steps: Vec::new(),
    }
}

/// What a dry run reports from the plan [`super::run_pending`] built, once
/// every read has passed: the registry's versions as present, each upload it
/// would start, and for each tag the Release it would create or complete.
/// The proof's notices stay in its rows, beside the plan.
pub(super) fn dry_run_of(reads: ReleaseContext<'_>, declared: &DeclaredAssets) -> Run {
    let ReleaseContext {
        token: _,
        repo: _,
        head: _,
        uploads,
        already,
        hook_packages: _,
        step_plan: _,
        tags,
        allowed,
        shortfalls,
        proof,
    } = reads;
    let mut lines = Vec::new();
    for (entry, runs) in &uploads {
        if entry.argv.is_empty() {
            lines.push(Row::from(*entry));
            continue;
        }
        lines.extend(runs.iter().map(|upload| Row {
            name: upload.name.clone(),
            version: upload.version.clone(),
            via: entry.label.clone(),
            note: None,
        }));
    }
    let releases = tags
        .iter()
        .map(
            |tag| match (&tag.found, assets_of(declared, &tag.plan.tag)) {
                (github::ExistingRelease::Published(_), _) => {
                    formatdoc!("would complete {tag}", tag = tag.plan.tag)
                }
                (github::ExistingRelease::DraftState(_), []) => {
                    formatdoc!("would create {tag}", tag = tag.plan.tag)
                }
                (github::ExistingRelease::DraftState(_), _) => {
                    formatdoc!("would create draft {tag}", tag = tag.plan.tag)
                }
            },
        )
        .collect();
    Run {
        outcome: Outcome::Released,
        published: Summary {
            packages: already.into_iter().chain(lines).collect(),
            releases,
        },
        allowed,
        shortfalls,
        warnings: Vec::new(),
        proof: proof.rows(),
        checked: None,
        created: proof.created(),
        awaiting_bootstrap: Vec::new(),
        steps: Vec::new(),
    }
}

/// What a dry run reports when `--stage-missing` would stage drafts for
/// first-publish bootstrap instead of publishing crates or creating tags.
pub(super) fn stage_dry_run(reads: ReleaseContext<'_>, declared: &DeclaredAssets) -> Run {
    let awaiting_bootstrap = reads.proof.missing_crates();
    let proof_rows = reads
        .proof
        .rows_after(&awaiting_bootstrap, &awaiting_bootstrap);
    let mut run = dry_run_of(reads, declared);
    run.outcome = Outcome::AwaitingBootstrap;
    run.proof = proof_rows;
    run.awaiting_bootstrap = awaiting_bootstrap;
    run
}

/// The pending commit at `head`.
///
/// The plan has HEAD only, so a plan that names another commit is a bug in
/// the plan, and fails before anything is published.
pub(super) fn at_head<'a>(pending: &'a pending::Plan, head: &str) -> Result<&'a pending::Commit> {
    let Some(here) = pending.at(head) else {
        let named: Vec<&str> = pending
            .commits
            .iter()
            .map(|commit| commit.sha.as_str())
            .collect();
        bail!(
            "the release plan names {}, not HEAD {head}",
            named.join(", ")
        );
    };
    Ok(here)
}
