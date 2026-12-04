//! `release bootstrap`: `release --new`, then `release trust` for each crate
//! that run created.
//!
//! crates.io's trusted publishing cannot create a crate, and an entry can only
//! be added to a crate that exists. So the first version of a crate goes up
//! with the registry token in a release that may create crates
//! ([`NewCrates`]), and the trusted publisher entry follows for every crate
//! the release created ([`crate::trust`]).
//!
//! The release is the one `release` runs, with its proofs and its draft
//! Release. This module chooses which crates it may create. When crates.io's
//! `PublishNew` burst limit (`429 Too Many Requests`) or any upload failure
//! occurs, it registers trusted publishing for every crate created so far,
//! then waits past `try again after` and resumes automatically until the
//! workspace finishes.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, ensure};
use verctl_core::config::Config;
use verctl_core::registry_token::{self, NewCrates, RegistryToken};
use verctl_registry::CratesIo;

use crate::Writes;
use crate::first_publish::{Row, State, TrustpubPolicy, select};
use crate::publish::{
    self, Allow, BootstrapWait, BurstHandling, Outcome, PendingRun, Scope, run_pending_with_burst,
};
use crate::rate_limit::Bucket;
use crate::registry_check::{Crate, crates_from_env};

/// What `release bootstrap` runs with.
#[derive(Debug)]
pub struct Request<'a> {
    /// The crates the release may create, or none for every crate crates.io
    /// lacks.
    pub names: &'a [String],
    /// Whether to plan and prove only, and write nothing.
    pub dry_run: bool,
    /// What the release leaves out, declares and starts. Its `new_crates` is
    /// replaced by the crates `names` select.
    pub scope: Scope,
    /// The proofs the release may go past.
    pub allow: Allow,
    /// The registry token, and the trusted-publishing token when it is set.
    pub registry_token: Option<&'a RegistryToken>,
    /// The crates.io index and API, and the owner's token for the entries.
    pub crates_io: CratesIo<'a>,
    /// Whether to enforce `trustpub_only = true` on created crates.
    pub trustpub_policy: TrustpubPolicy,
}

/// Release with `--new`, registering the trusted publisher entry of each crate
/// the release created (including across crates.io `PublishNew` burst pauses),
/// and return both. Under `--dry-run` the second part lists an entry it would
/// add for each crate the release would create.
///
/// A crate named in `request.names` is the only kind the release may create,
/// and another crate crates.io lacks fails its proof.
///
/// # Errors
///
/// Returns an error, before any write, when a real run lacks the registry
/// token or the owner's token, naming each missing one. It also returns one
/// when `request.names` contains a crate the repository does not upload, and
/// under the conditions of [`publish::run_pending`].
pub fn run(
    config: &Config,
    config_path: &Path,
    root: &Path,
    request: &Request<'_>,
) -> Result<(publish::Run, Vec<Row>)> {
    registry_token::refuse_ci_new_crates()?;
    if !request.dry_run {
        require_tokens(request)?;
    }
    let (crates, repository) = crates_from_env(config, config_path, root)?;
    select(&crates, request.names)?;
    let scope = Scope {
        new_crates: if request.names.is_empty() {
            NewCrates::Every
        } else {
            NewCrates::Only(request.names.to_vec())
        },
        stage_missing: false,
        ..request.scope.clone()
    };
    let mode = if request.dry_run { Writes::DryRun } else { Writes::Apply };
    let mut trusted_rows = Vec::new();
    let policies = crate_policies(&crates, request.trustpub_policy);
    let mut run = {
        let mut burst = match (
            request.dry_run,
            repository.as_ref(),
            request.crates_io.owner_token,
        ) {
            (false, Some(repository), Some(owner_token)) => {
                BurstHandling::TrustAndWait(BootstrapWait {
                    api: request.crates_io.api,
                    owner_token,
                    repository,
                    workflow: &config.release_workflow,
                    trusted: &mut trusted_rows,
                    policies: &policies,
                    new_crates: Bucket::publish_new(),
                    updates: Bucket::publish_update(),
                })
            }
            _ => BurstHandling::release_only(),
        };
        let inputs = PendingRun {
            config,
            config_path,
            root,
            mode,
            scope: &scope,
            allow: request.allow,
            registry_token: request.registry_token,
            crates_io: request.crates_io,
        };
        run_pending_with_burst(&inputs, &mut burst)?
    };
    if run.created.is_empty() || !matches!(run.outcome, Outcome::Released | Outcome::DeferredToOidc)
    {
        return Ok((run, Vec::new()));
    }
    let rows = if request.dry_run {
        run.created
            .iter()
            .map(|name| Row::of(name, State::WouldAdd))
            .collect()
    } else {
        trusted_rows
    };
    let trusted: Vec<String> = rows
        .iter()
        .filter(|row| {
            matches!(
                row.state,
                State::Added | State::Enforced | State::AlreadySet
            )
        })
        .map(|row| row.name.clone())
        .collect();
    if let Some(checked) = &run.checked {
        run.proof = checked.rows_after(&run.created, &trusted);
    }
    warn_skipped_trustpub_only(
        request.trustpub_policy,
        &crates,
        &run.created,
        &mut run.warnings,
    );
    Ok((run, rows))
}

fn crate_policies(crates: &[Crate], requested: TrustpubPolicy) -> BTreeMap<String, TrustpubPolicy> {
    crates
        .iter()
        .map(|listed| {
            let policy = if requested == TrustpubPolicy::Enforce && listed.trusted_publishing_only {
                TrustpubPolicy::Enforce
            } else {
                TrustpubPolicy::Skip
            };
            (listed.name.clone(), policy)
        })
        .collect()
}

fn warn_skipped_trustpub_only(
    requested: TrustpubPolicy,
    crates: &[Crate],
    created: &[String],
    warnings: &mut Vec<String>,
) {
    if requested != TrustpubPolicy::Skip {
        return;
    }
    for name in created {
        let config_requires = crates
            .iter()
            .find(|listed| listed.name == *name)
            .is_some_and(|listed| listed.trusted_publishing_only);
        if config_requires {
            warnings.push(format!(
                "{name}: --allow-token-publish skipped enabling trustpub_only while .config/ver.toml requires trusted_publishing_only; set `trusted_publishing_only = false` in .config/ver.toml or run `verctl release trust {name}` before the next check"
            ));
        }
    }
}

/// Fail naming each token a real run lacks: the registry token that creates
/// the crates, and the owner's token that adds their entries, so no crate is
/// created without one.
fn require_tokens(request: &Request<'_>) -> Result<()> {
    let mut missing = Vec::new();
    if request.registry_token.is_none() {
        missing.push(format!(
            "{} is unset: set it to the crates.io token that creates new crates",
            registry_token::SECRET
        ));
    }
    if request.crates_io.owner_token.is_none() {
        missing.push(format!(
            "{} is unset: set it to an owner's crates.io token with the trusted-publishing scope, which adds each crate's entry",
            registry_token::OWNER
        ));
    }
    ensure!(
        missing.is_empty(),
        "release bootstrap creates and registers nothing until each token is set: {}",
        missing.join("; ")
    );
    Ok(())
}
