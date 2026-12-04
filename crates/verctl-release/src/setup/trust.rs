//! `release trust`: add this repository's trusted publisher entry to each
//! crate that has none.
//!
//! crates.io accepts duplicate entries, up to 5 per crate, so a create without
//! the list first would not be idempotent. The step lists each crate's
//! entries and adds one only when none names the repository and the workflow
//! file `release_workflow` names, the entry `check trust` proves. It never
//! edits or deletes another entry.

use std::path::Path;

use anyhow::{Context, Result};
use verctl_core::config::Config;
use verctl_core::registry_token::OWNER;
use verctl_github::Repo;
use verctl_registry::{
    self as registry, CratesIo, CreateOutcome, PublishAccess, TrustedPublishers,
    TrustpubOnlyOutcome,
};

use crate::Writes;
use crate::first_publish::{Row, State, TrustpubPolicy, select};
use crate::registry_check::{crates_from_env, names, slug};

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
/// The repository comes from [`crate::forge::repo`], the workflow from
/// `config.release_workflow`, and the entry names no environment.
///
/// # Errors
///
/// Returns an error, before any request to crates.io, when the owner's token
/// is unset. It also returns one when the default branch cannot be fetched,
/// the repository does not resolve, or `request.names` contains a crate the
/// repository does not upload.
pub fn run(config: &Config, root: &Path, request: &Request<'_>) -> Result<Vec<Row>> {
    run_at(
        config,
        &crate::forge::default_config_path(root),
        root,
        request,
    )
}

/// Like [`run`], classifying crates against `config_path` at the default
/// branch's tip instead of assuming `.ctl/ver.yaml`.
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
    let token = request.crates_io.owner_token.with_context(|| {
        format!(
            "release trust needs an owner's crates.io token with the trusted-publishing scope: set {OWNER}"
        )
    })?;
    let (crates, repository) = crates_from_env(config, config_path, root)?;
    let selected = select(&crates, request.names)?;
    let Some(repository) = repository else {
        return Ok(Vec::new());
    };
    let items: Vec<(&str, TrustpubPolicy)> = selected
        .iter()
        .map(|listed| {
            let policy =
                if request.policy == TrustpubPolicy::Enforce && listed.trusted_publishing_only {
                    TrustpubPolicy::Enforce
                } else {
                    TrustpubPolicy::Skip
                };
            (listed.name.as_str(), policy)
        })
        .collect();
    Ok(add(
        &items,
        request.crates_io.api,
        token,
        &repository,
        &config.release_workflow,
        request.mode,
    ))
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
    let needs_enforce =
        policy == TrustpubPolicy::Enforce && current_access == PublishAccess::AllowTokens;
    if entries
        .iter()
        .any(|entry| names(entry, repository, workflow))
    {
        if !needs_enforce {
            return Ok(State::AlreadySet);
        }
        if mode.is_dry_run() {
            return Ok(State::WouldEnforce);
        }
        return enforce_trustpub_only(name, api, token, State::Enforced);
    }
    if entries.len() >= LIMIT {
        return Ok(State::Failed {
            message: format!(
                "{name}: has {count} trusted publisher entries, the crates.io limit of {LIMIT}, and none names {repository} and {workflow}; remove one on crates.io",
                count = entries.len(),
                repository = slug(repository),
            ),
        });
    }
    if mode.is_dry_run() {
        return Ok(State::WouldAdd);
    }
    match registry::crates_io_add_github_config(api, name, token, repository, workflow)? {
        CreateOutcome::Created if needs_enforce => {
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
