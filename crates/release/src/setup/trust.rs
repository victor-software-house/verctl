//! `release trust`: add this repository's trusted publisher entry to each
//! crate that has none.
//!
//! crates.io accepts duplicate entries, up to 5 per crate, so a create without
//! the list first would not be idempotent. The step lists each crate's
//! entries and adds one only when none names the repository and the workflow
//! file `release_workflow` names, the entry `check trust` proves. It never
//! edits or deletes another entry.

use std::env;
use std::path::Path;

use anyhow::{Context, Result};
use verctl_core::config::Config;
use verctl_core::registry_token::{OWNER, SECRET};
use verctl_github::Repo;
use verctl_registry::protocol::{
    EnforcementRequest, EntryMatch, ReconcileMode, TokenPublishState, TrustPlan, plan_trust_step,
};
use verctl_registry::{
    self as registry, CratesIo, CreateOutcome, PublishAccess, TrustedPublishers,
    TrustpubOnlyOutcome,
};

use crate::first_publish::{Row, State, TrustpubPolicy};
use crate::registry_check::{crates_from_env, names, slug};
use crate::setup::npm::{discover_npm_packages, select_npm, trust_npm, validate_selected_names};
use crate::{Writes, forge};

/// How many trusted publisher entries crates.io allows one crate.
const LIMIT: usize = 5;

/// What `release trust` runs with.
#[derive(Debug)]
#[non_exhaustive]
pub struct Request<'a> {
    /// The crates to handle, or none for every crate the repository uploads
    /// to crates.io.
    pub names: &'a [String],
    /// Whether to list the entries it would add and send no `POST` or `PATCH`.
    pub mode: Writes,
    /// The crates.io API and the owner's token. The index is unused.
    pub crates_io: CratesIo<'a>,
    /// Whether to enforce `trustpub_only = true` after confirming the trusted
    /// publisher entry (default [`TrustpubPolicy::Enforce`]).
    pub policy: TrustpubPolicy,
}

impl<'a> Request<'a> {
    /// A request for `names`, or for every crate when it is empty.
    #[must_use]
    pub const fn new(names: &'a [String], mode: Writes, crates_io: CratesIo<'a>) -> Self {
        Self {
            names,
            mode,
            crates_io,
            policy: TrustpubPolicy::Enforce,
        }
    }

    /// Override whether `release trust` enforces crates.io `trustpub_only`.
    #[must_use]
    pub const fn with_policy(mut self, policy: TrustpubPolicy) -> Self {
        self.policy = policy;
        self
    }
}

/// Add the entry to each crate `request` selects, and enforce
/// `trustpub_only = true` when both `request.policy` and the crate's config
/// require it. A crate that fails does not stop the others.
///
/// The repository comes from [`forge::repo`], the workflow from
/// `config.release_workflow`, and the entry names no environment.
///
/// # Errors
///
/// Returns an error, before any request to crates.io, when the owner's token
/// is unset. It also returns one when the default branch cannot be fetched,
/// the repository does not resolve, or `request.names` contains a crate the
/// repository does not upload.
pub fn run(config: &Config, root: &Path, request: &Request<'_>) -> Result<Vec<Row>> {
    run_at(config, &forge::default_config_path(root)?, root, request)
}

/// Like [`run`], classifying crates against `config_path` at the default
/// branch's tip instead of discovering `.config/ver.<ext>` under `root`.
///
/// # Errors
///
/// Returns the same errors as [`run`].
pub fn run_at(
    config: &Config,
    config_path: &Path,
    root: &Path,
    request: &Request<'_>,
) -> Result<Vec<Row>> {
    let (crates, repository) = crates_from_env(config, config_path, root)?;
    let npm_packages = discover_npm_packages(config, root)?;
    validate_selected_names(&crates, &npm_packages, request.names)?;
    if crates.is_empty() && npm_packages.is_empty() {
        return Ok(Vec::new());
    }
    let selected_crates: Vec<_> = crates
        .iter()
        .filter(|listed| request.names.is_empty() || request.names.contains(&listed.name))
        .collect();
    let selected_npm = select_npm(&npm_packages, request.names);
    let repository = match repository {
        Some(repo) => repo,
        None if !selected_npm.is_empty() => forge::repo(root)?,
        None => return Ok(Vec::new()),
    };
    let mut rows = Vec::new();
    if !selected_crates.is_empty() {
        let token = request.crates_io.owner_token.with_context(|| {
            format!(
                "release trust needs an owner's crates.io token with the trusted-publishing scope: set {OWNER}"
            )
        })?;
        let items: Vec<(&str, TrustpubPolicy)> = selected_crates
            .iter()
            .map(|listed| {
                let policy = if request.policy == TrustpubPolicy::Enforce
                    && listed.trusted_publishing_only
                {
                    TrustpubPolicy::Enforce
                } else {
                    TrustpubPolicy::Skip
                };
                (listed.name.as_str(), policy)
            })
            .collect();
        rows.extend(add(
            &items,
            request.crates_io.api,
            token,
            &repository,
            &config.release_workflow,
            request.mode,
        ));
    }
    if !selected_npm.is_empty() {
        let npm_token = env::var(SECRET).ok().filter(|v| !v.is_empty());
        rows.extend(trust_npm(
            &selected_npm,
            &repository,
            &config.release_workflow,
            request.mode,
            npm_token.as_deref(),
        )?);
    }
    Ok(rows)
}

/// One row for each `(name, policy)` pair, adding the GitHub trusted publisher
/// entry if missing and enforcing `trustpub_only = true` after the entry is
/// confirmed present.
pub(crate) fn add(
    items: &[(&str, TrustpubPolicy)],
    api: &str,
    token: &str,
    repository: &Repo,
    workflow: &str,
    mode: Writes,
) -> Vec<Row> {
    items
        .iter()
        .map(|&(name, policy)| {
            let state = entry(name, policy, api, token, repository, workflow, mode).unwrap_or_else(
                |error| State::Failed {
                    message: format!("{name}: {error:#}"),
                },
            );
            Row::of(name, state)
        })
        .collect()
}

/// What happens to `name`'s entries and `trustpub_only` setting.
fn entry(
    name: &str,
    policy: TrustpubPolicy,
    api: &str,
    token: &str,
    repository: &Repo,
    workflow: &str,
    mode: Writes,
) -> Result<State> {
    let Some(current_access) = registry::crates_io_trustpub_only(api, name)? else {
        return Ok(State::Failed {
            message: format!(
                "{name}: missing from crates.io; run `verctl release bootstrap {name}`"
            ),
        });
    };
    let entries = match registry::crates_io_github_configs(api, name, token)? {
        TrustedPublishers::Listed(entries) => entries,
        TrustedPublishers::Refused { detail } => {
            return Ok(State::Failed {
                message: format!(
                    "{name}: crates.io refused to list its trusted publishers ({detail}); the token's user must be an owner of the crate"
                ),
            });
        }
    };
    let matched = if entries
        .iter()
        .any(|entry| names(entry, repository, workflow))
    {
        EntryMatch::Present
    } else {
        EntryMatch::Missing
    };
    let token_state = match current_access {
        PublishAccess::AllowTokens => TokenPublishState::TokensAllowed,
        PublishAccess::TrustedOnly => TokenPublishState::TrustedOnlyOrUnsupported,
    };
    let enforcement = match policy {
        TrustpubPolicy::Enforce => EnforcementRequest::Enforce,
        TrustpubPolicy::Skip => EnforcementRequest::Skip,
    };
    let reconcile_mode =
        if mode.is_dry_run() { ReconcileMode::DryRun } else { ReconcileMode::Apply };
    match plan_trust_step(
        matched,
        entries.len(),
        Some(LIMIT),
        token_state,
        enforcement,
        reconcile_mode,
    ) {
        TrustPlan::AlreadySet => Ok(State::AlreadySet),
        TrustPlan::WouldAdd => Ok(State::WouldAdd),
        TrustPlan::WouldEnforce => Ok(State::WouldEnforce),
        TrustPlan::AtLimit { count, limit } => Ok(State::Failed {
            message: format!(
                "{name}: has {count} trusted publisher entries, the crates.io limit of {limit}, and none names {repository} and {workflow}; remove one on crates.io",
                repository = slug(repository),
            ),
        }),
        TrustPlan::EnforceOnly => enforce_trustpub_only(name, api, token, State::Enforced),
        TrustPlan::Create { then_enforce } => {
            match registry::crates_io_add_github_config(api, name, token, repository, workflow)? {
                CreateOutcome::Created if then_enforce == EnforcementRequest::Enforce => {
                    enforce_trustpub_only(name, api, token, State::Added)
                }
                CreateOutcome::Created => Ok(State::Added),
                CreateOutcome::AtLimit { detail } => Ok(State::Failed {
                    message: format!(
                        "{name}: at the crates.io limit of {LIMIT} trusted publisher entries ({detail})"
                    ),
                }),
                CreateOutcome::Refused { detail } => Ok(State::Failed {
                    message: format!("{name}: crates.io refused the entry ({detail})"),
                }),
            }
        }
    }
}

fn enforce_trustpub_only(name: &str, api: &str, token: &str, on_success: State) -> Result<State> {
    match registry::crates_io_set_trustpub_only(api, name, token, PublishAccess::TrustedOnly)? {
        TrustpubOnlyOutcome::Updated => Ok(on_success),
        TrustpubOnlyOutcome::Refused { detail } => Ok(State::Failed {
            message: format!(
                "{name}: crates.io refused to enable trustpub_only ({detail}); the token must carry the trusted-publishing scope for an owner with a verified email"
            ),
        }),
    }
}
