use std::collections::BTreeSet;

use serde::Serialize;
use verctl_core::config::ReleaseCheck;
use verctl_core::registry_token::OWNER;
use verctl_github::Repo;
use verctl_registry::GithubConfig;

use super::{Evidence, Origin, TrustpubOnly, trustpub_only_fix};
use crate::gate::Gate;
use crate::trust_check;

/// What the release proof found.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Proof {
    /// The `registry` report, or `None` when `release_checks` leaves it out.
    pub registry: Option<Report>,
    /// The `trust` report, or `None` when it did not run.
    pub trust: Option<trust_check::Report>,
    /// Whether `release_checks` names `trust` and no owner's token was set,
    /// so it did not run.
    pub trust_skipped: bool,
}

impl Proof {
    /// The crates the `registry` check passes because the run creates them.
    #[must_use]
    pub fn created(&self) -> Vec<String> {
        self.registry.as_ref().map_or_else(Vec::new, |report| {
            report
                .crates
                .iter()
                .filter(|row| row.state == State::Creates)
                .map(|row| row.name.clone())
                .collect()
        })
    }

    /// The crates crates.io lacks that failed the existence proof, sorted and
    /// without repeats.
    #[must_use]
    pub fn missing_crates(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        if let Some(report) = &self.registry {
            for row in &report.crates {
                if row.state == State::Missing {
                    names.insert(row.name.clone());
                }
            }
        }
        if let Some(trust_check::Report::Set {
            crates,
            repository: _,
            workflow: _,
        }) = &self.trust
        {
            for row in crates {
                if row.state == trust_check::State::Missing {
                    names.insert(row.name.clone());
                }
            }
        }
        names.into_iter().collect()
    }

    /// Whether the release proof failed solely because one or more crates are
    /// missing from crates.io and await first-publish bootstrap.
    #[must_use]
    pub fn only_missing_crates(&self) -> bool {
        if self.missing_crates().is_empty() {
            return false;
        }
        let registry_clean = self.registry.as_ref().is_none_or(|report| {
            report.gate.iter().all(|gate| gate.failures().is_empty())
                && report
                    .crates
                    .iter()
                    .all(|row| row.state == State::Missing || row.failure().is_none())
        });
        let trust_clean = self.trust.as_ref().is_none_or(|report| match report {
            trust_check::Report::Unset { variable: _ } => false,
            trust_check::Report::Set {
                crates,
                repository: _,
                workflow: _,
            } => crates.iter().all(|row| match row.state {
                trust_check::State::Missing
                | trust_check::State::New
                | trust_check::State::Creates
                | trust_check::State::Trusted => true,
                trust_check::State::AllowsTokens
                | trust_check::State::Untrusted { entries: _ }
                | trust_check::State::Refused { detail: _ } => false,
            }),
        });
        registry_clean && trust_clean
    }

    /// One message per failed proof of either check.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                ProofRow::Failed { message, check: _ } => Some(message),
                ProofRow::Notice {
                    check: _,
                    message: _,
                }
                | ProofRow::Skipped {
                    check: _,
                    variable: _,
                } => None,
            })
            .collect()
    }

    /// [`rows`](Self::rows) after a run that created `created` and added the
    /// trusted publisher entry of `trusted`, each by the name crates.io knows
    /// it.
    /// The run resolved every `registry` notice of a created crate, and the
    /// `trust` notice of a crate whose entry it added, so none is left to
    /// report.
    /// A created crate whose entry is not added keeps its `trust` notice,
    /// which is then the only prompt to add it.
    #[must_use]
    pub fn rows_after(&self, created: &[String], trusted: &[String]) -> Vec<ProofRow> {
        let mut resolved = self.clone();
        if let Some(report) = &mut resolved.registry {
            report.crates.retain(|row| !created.contains(&row.name));
        }
        if let Some(trust_check::Report::Set {
            crates,
            repository: _,
            workflow: _,
        }) = &mut resolved.trust
        {
            crates.retain(|row| !trusted.contains(&row.name));
        }
        resolved.rows()
    }

    /// Every row beyond a pass, check by check: each failure, then each
    /// notice, then `trust` when it was skipped.
    #[must_use]
    pub fn rows(&self) -> Vec<ProofRow> {
        let found = |check: ReleaseCheck, failures: Vec<String>, notices: Vec<String>| {
            failures
                .into_iter()
                .map(move |message| ProofRow::Failed { check, message })
                .chain(
                    notices
                        .into_iter()
                        .map(move |message| ProofRow::Notice { check, message }),
                )
        };
        let mut rows = Vec::new();
        if let Some(report) = &self.registry {
            rows.extend(found(
                ReleaseCheck::Registry,
                report.failures(),
                report.notices(),
            ));
        }
        if let Some(report) = &self.trust {
            rows.extend(found(
                ReleaseCheck::Trust,
                report.failures(),
                report.notices(),
            ));
        }
        if self.trust_skipped {
            rows.push(ProofRow::Skipped {
                check: ReleaseCheck::Trust,
                variable: OWNER,
            });
        }
        rows
    }
}

/// One row of the release proof beyond a pass, as the release report shows
/// it.
///
/// Not `#[non_exhaustive]`: the binary shows every row, so a new one fails
/// its build until it is shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "row", rename_all = "kebab-case")]
pub enum ProofRow {
    /// A proof that failed. A dry run reports it beside the plan; `release`
    /// stops before the draft instead.
    Failed {
        /// The check whose proof failed.
        check: ReleaseCheck,
        /// What failed, naming the crate and what to change.
        message: String,
    },
    /// A proof that passed without running, such as a crate that needs its
    /// bootstrap.
    Notice {
        /// The check that passed it.
        check: ReleaseCheck,
        /// What passed unproven.
        message: String,
    },
    /// A check `release_checks` names that did not run, because `variable`
    /// contains no owner's token.
    Skipped {
        /// The check that did not run.
        check: ReleaseCheck,
        /// The variable to set for it to run.
        variable: &'static str,
    },
}

/// Whether `entry` names `repository`, compared as GitHub compares names,
/// without case, and exactly `workflow`.
pub(crate) fn names(entry: &GithubConfig, repository: &Repo, workflow: &str) -> bool {
    entry
        .repository_owner
        .eq_ignore_ascii_case(&repository.owner)
        && entry.repository_name.eq_ignore_ascii_case(&repository.name)
        && entry.workflow_filename == workflow
}

/// `owner/name`.
pub(crate) fn slug(repository: &Repo) -> String {
    format!("{}/{}", repository.owner, repository.name)
}

/// The fix for a crate crates.io lacks while the default branch has it.
pub(crate) fn bootstrap_fix(name: &str) -> String {
    format!(
        "{name}: missing from crates.io, though the default branch has it; run `verctl release bootstrap {name}` at the default branch's tip"
    )
}

/// The failure for a never-published standalone package off `0.0.0`.
fn zero_fix(name: &str, version: &str) -> String {
    format!(
        "{name}: not on crates.io, and its version {version} is not 0.0.0; a never-published standalone package starts at 0.0.0, which `verctl release bootstrap {name}` publishes"
    )
}

/// The notice for a crate only the checked commit adds.
pub(crate) fn bootstrap_notice(name: &str) -> String {
    format!(
        "{name}: not on crates.io yet; it needs `verctl release bootstrap {name}` once it lands on the default branch"
    )
}

/// What `check registry` found: one row per crate, in upload order.
///
/// Not `#[non_exhaustive]`: the binary builds one in its presentation tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// One row per crate.
    pub crates: Vec<Row>,
    /// The release gate, or `None` when the run is the release itself or its
    /// dry run, which skips it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
}

impl Report {
    /// One message per failed proof of a crate, naming it and what to
    /// change.
    #[must_use]
    pub fn crate_failures(&self) -> Vec<String> {
        self.crates.iter().flat_map(Row::failures).collect()
    }

    /// [`Self::crate_failures`], then one message per pending release the
    /// gate blocks.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        let mut failures = self.crate_failures();
        failures.extend(self.gate.iter().flat_map(Gate::failures));
        failures
    }

    /// One message per proof that passed without running: a crate that
    /// needs its bootstrap, or a crate with no owner proof; then each notice
    /// of the gate.
    #[must_use]
    pub fn notices(&self) -> Vec<String> {
        let mut notices: Vec<String> = self.crates.iter().filter_map(Row::notice).collect();
        notices.extend(self.gate.iter().flat_map(Gate::notices));
        notices
    }
}

/// One crate's row in the `registry` report.
///
/// Not `#[non_exhaustive]`: the binary builds one in its presentation tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// The crate name.
    pub name: String,
    /// Where this crate originates relative to the default branch.
    pub origin: Origin,
    /// What crates.io has, and what the check made of it.
    #[serde(flatten)]
    pub state: State,
}

impl Row {
    /// Every failed proof of this crate, in order, empty when it passed.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        match &self.state {
            State::Missing => vec![bootstrap_fix(&self.name)],
            State::NotAtZero { version } => vec![zero_fix(&self.name, version)],
            State::Present {
                owners,
                lacking,
                expected: _,
                trusted: _,
                trustpub_only,
            } => {
                let mut problems = Vec::new();
                if !lacking.is_empty() {
                    problems.push(format!(
                        "{name}: lacks owner {lacking} on crates.io, which lists {found}; add it with `cargo owner --add`, or change owners in .config/ver.toml",
                        name = self.name,
                        lacking = lacking.join(", "),
                        found = if owners.is_empty() {
                            "no user owner".to_owned()
                        } else {
                            owners.join(", ")
                        },
                    ));
                }
                if *trustpub_only == TrustpubOnly::Unprotected {
                    problems.push(trustpub_only_fix(&self.name));
                }
                problems
            }
            State::New | State::Creates => Vec::new(),
        }
    }

    /// Why this crate failed, or `None` when it passed.
    #[must_use]
    pub fn failure(&self) -> Option<String> {
        self.failures().into_iter().next()
    }

    /// What passed without being proven, or `None`.
    #[must_use]
    pub fn notice(&self) -> Option<String> {
        match &self.state {
            State::New if self.origin == Origin::DefaultBranch => Some(format!(
                "{name}: not on crates.io yet; finish repairing the release and run `verctl release bootstrap {name}`",
                name = self.name
            )),
            State::New => Some(bootstrap_notice(&self.name)),
            State::Creates => Some(format!(
                "{name}: crates.io lacks it; this run creates it with the registry token",
                name = self.name
            )),
            State::Present {
                expected: None,
                owners: _,
                lacking: _,
                trusted: _,
                trustpub_only: _,
            } => Some(format!(
                "{name}: owner proof skipped; set owners in .config/ver.toml to prove them",
                name = self.name
            )),
            State::Missing
            | State::NotAtZero { version: _ }
            | State::Present {
                owners: _,
                expected: _,
                lacking: _,
                trusted: _,
                trustpub_only: _,
            } => None,
        }
    }
}

/// What crates.io has for a crate.
///
/// Not `#[non_exhaustive]`: the binary labels every state, so a new one fails
/// its build until it has a label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum State {
    /// crates.io lacks a crate the default branch has: the check fails.
    Missing,
    /// crates.io lacks a new pull-request crate, a post-tag workspace member,
    /// or a default-branch crate awaiting bootstrap during a repair.
    /// The check passes and emits a bootstrap notice.
    New,
    /// crates.io lacks a standalone package whose version is not `0.0.0`,
    /// where a never-published package starts: the check fails, whether the
    /// default branch has the crate or not.
    NotAtZero {
        /// The version the package has.
        version: String,
    },
    /// crates.io lacks the crate and the run, started with `--new`,
    /// creates it with the registry token: the check passes with a notice.
    Creates,
    /// crates.io has the crate.
    Present {
        /// The user logins crates.io lists as owners.
        owners: Vec<String>,
        /// The logins `owners` expects, or `None` when the owner proof is
        /// skipped.
        expected: Option<Vec<String>>,
        /// Each expected login crates.io does not list. The check fails when
        /// any is.
        lacking: Vec<String>,
        /// How the newest version reached crates.io, as evidence only.
        trusted: Evidence,
        /// Whether crates.io restricts uploads to Trusted Publishing only.
        trustpub_only: TrustpubOnly,
    },
}
