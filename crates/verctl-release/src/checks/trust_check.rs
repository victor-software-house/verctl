//! The `trust` check: proves each crates.io crate lists this repository and
//! `release_workflow` as a trusted publisher.
//!
//! `trust` needs an owner's token in `VERCTL_OWNER_TOKEN`, because crates.io
//! serves trusted publisher entries to owners alone.

use std::path::Path;

use anyhow::Result;
use serde::Serialize;
use verctl_core::config::Config;
use verctl_core::registry_token::{NewCrates, OWNER};
use verctl_github::Repo;
use verctl_registry::{self as registry, GithubConfig, PublishAccess, TrustedPublishers};

use crate::registry_check::{
    Crate, Origin, bootstrap_fix, bootstrap_notice, crates_from_env, names, slug, trustpub_only_fix,
};

/// `check trust`: each crate of `config` against the trusted publisher
/// entries the crates.io API at `api` serves to `token`, an owner's token.
/// Without a token it sends no request and reads no branch, and the report
/// fails naming `VERCTL_OWNER_TOKEN`.
///
/// # Errors
///
/// Returns an error under the conditions of [`crate::registry_check::registry`]
/// and [`prove`].
pub fn check(config: &Config, root: &Path, api: &str, token: Option<&str>) -> Result<Report> {
    check_at(
        config,
        &crate::forge::default_config_path(root),
        root,
        api,
        token,
    )
}

/// Like [`check`], reading `config_path` at the default branch's tip when
/// classifying crate origins.
///
/// # Errors
///
/// Returns an error under the conditions of [`check`].
pub fn check_at(
    config: &Config,
    config_path: &Path,
    root: &Path,
    api: &str,
    token: Option<&str>,
) -> Result<Report> {
    let Some(token) = token else {
        return Ok(Report::Unset { variable: OWNER });
    };
    let (crates, repository) = crates_from_env(config, config_path, root)?;
    let Some(repository) = repository else {
        return Ok(Report::Set {
            repository: None,
            workflow: config.release_workflow.clone(),
            crates: Vec::new(),
        });
    };
    prove(
        &crates,
        api,
        token,
        &repository,
        &config.release_workflow,
        &NewCrates::Off,
    )
}

/// The `trust` proof of each of `crates`: an entry must name `repository`
/// and `workflow`. A crate crates.io lacks is judged as `registry` judges
/// it, and its entries are not read. A crate whose entries crates.io refuses
/// to the token fails alone, and the other crates are still checked.
///
/// A crate crates.io lacks that `new_crates` allows passes with a notice to
/// add its entry once the run creates it.
///
/// # Errors
///
/// Returns an error when an owners request fails, as described for
/// [`registry::crates_io_user_owners`], or an entries request fails, as
/// described for [`registry::crates_io_github_configs`].
pub fn prove(
    crates: &[Crate],
    api: &str,
    token: &str,
    repository: &Repo,
    workflow: &str,
    new_crates: &NewCrates,
) -> Result<Report> {
    let mut rows = Vec::with_capacity(crates.len());
    for listed in crates {
        let state = match registry::crates_io_user_owners(api, &listed.name)? {
            None if new_crates.allows(&listed.name) => State::Creates,
            None if listed.origin == Origin::DefaultBranch => State::Missing,
            None => State::New,
            Some(_) => match registry::crates_io_github_configs(api, &listed.name, token)? {
                TrustedPublishers::Listed(entries)
                    if entries
                        .iter()
                        .any(|entry| names(entry, repository, workflow)) =>
                {
                    let access = registry::crates_io_trustpub_only(api, &listed.name)?
                        .unwrap_or(PublishAccess::AllowTokens);
                    if listed.trusted_publishing_only && access == PublishAccess::AllowTokens {
                        State::AllowsTokens
                    } else {
                        State::Trusted
                    }
                }
                TrustedPublishers::Listed(entries) => State::Untrusted { entries },
                TrustedPublishers::Refused { detail } => State::Refused { detail },
            },
        };
        rows.push(Row {
            name: listed.name.clone(),
            origin: listed.origin,
            state,
        });
    }
    Ok(Report::Set {
        repository: Some(slug(repository)),
        workflow: workflow.to_owned(),
        crates: rows,
    })
}

/// What `check trust` found.
///
/// Not `#[non_exhaustive]`: the binary renders every state, so a new one fails
/// its build until it is rendered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "token", rename_all = "kebab-case")]
pub enum Report {
    /// No owner's token: no entry was read, and the check fails.
    Unset {
        /// The variable to set.
        variable: &'static str,
    },
    /// The entries read with the token.
    Set {
        /// The `owner/name` an entry must name, or `None` when no crate
        /// publishes to crates.io.
        repository: Option<String>,
        /// The workflow file an entry must name: `release_workflow`.
        workflow: String,
        /// One row per crate, in upload order.
        crates: Vec<Row>,
    },
}

impl Report {
    /// One message per failed proof, naming its crate and what to change.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        match self {
            Self::Unset { variable } => vec![format!(
                "{variable} is unset: set it to an owner's crates.io token with the trusted-publishing scope to prove the trusted publishers"
            )],
            Self::Set {
                repository,
                workflow,
                crates,
            } => crates
                .iter()
                .filter_map(|row| match &row.state {
                    State::Missing => Some(bootstrap_fix(&row.name)),
                    State::Untrusted { entries: _ } => Some(format!(
                        "{name}: lacks a trusted publisher for {workflow} in {repository}; add one on crates.io that names this repository and workflow file",
                        name = row.name,
                        repository = repository.as_deref().unwrap_or("this repository"),
                    )),
                    State::AllowsTokens => Some(trustpub_only_fix(&row.name)),
                    State::Refused { detail } => Some(format!(
                        "{name}: crates.io refused to list its trusted publishers ({detail}); the token's user must be an owner of the crate",
                        name = row.name,
                    )),
                    State::New | State::Creates | State::Trusted => None,
                })
                .collect(),
        }
    }

    /// One notice per crate that needs its bootstrap, and one per crate the
    /// run creates, which then needs its entry.
    #[must_use]
    pub fn notices(&self) -> Vec<String> {
        match self {
            Self::Unset { variable: _ } => Vec::new(),
            Self::Set { crates, repository: _, workflow: _ } => crates
                .iter()
                .filter_map(|row| match row.state {
                    State::New => Some(bootstrap_notice(&row.name)),
                    State::Creates => Some(format!(
                        "{name}: crates.io lacks it; add its entry with `verctl release trust {name}` after this run creates it",
                        name = row.name
                    )),
                    State::Trusted
                    | State::AllowsTokens
                    | State::Untrusted { entries: _ }
                    | State::Missing
                    | State::Refused { detail: _ } => None,
                })
                .collect(),
        }
    }
}

/// One crate's row in the `trust` report.
///
/// Not `#[non_exhaustive]`: the binary builds one in its presentation tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// The crate name.
    pub name: String,
    /// Where this crate originates relative to the default branch.
    pub origin: Origin,
    /// What the check found.
    #[serde(flatten)]
    pub state: State,
}

/// What `check trust` found for one crate.
///
/// Not `#[non_exhaustive]`: the binary labels every state, so a new one fails
/// its build until it has a label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum State {
    /// An entry names the repository and the workflow file, and `trustpub_only`
    /// satisfies `.ctl/ver.yaml`.
    Trusted,
    /// An entry names the repository and workflow, but crates.io still allows
    /// API-token publishing (`trustpub_only = false`) while `.ctl/ver.yaml`
    /// requires trusted-publishing-only mode: the check fails.
    AllowsTokens,
    /// No entry names both: the check fails.
    Untrusted {
        /// The entries crates.io has for the crate.
        entries: Vec<GithubConfig>,
    },
    /// crates.io lacks a crate the default branch has: the check fails.
    Missing,
    /// crates.io lacks a crate only the checked commit adds: the check
    /// passes, and the crate needs its bootstrap once it lands.
    New,
    /// crates.io lacks a crate the run, started with `--new`, creates:
    /// the check passes, and the crate needs its entry once the run creates
    /// it.
    Creates,
    /// crates.io refused to list the entries to the token, because its user
    /// does not own the crate: the check fails for this crate alone.
    Refused {
        /// crates.io's reason.
        detail: String,
    },
}
