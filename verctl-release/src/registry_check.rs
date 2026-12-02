//! The `registry` and `trust` checks: what crates.io must have before a
//! release uploads anything.
//!
//! `registry` needs no token for its crate proofs. For each crate the
//! repository publishes to crates.io, it proves that the crate exists and
//! lists every login `owners` expects. As evidence and not as proof, it
//! reports how the newest version reached crates.io.
//!
//! The command adds the release gate of [`crate::gate`] to the report
//! ([`Report::gate`]); [`prove`], which `release` runs, leaves it
//! out, because that run is the release the gate waits for.
//!
//! `trust` needs an owner's token in `VERCTL_OWNER_TOKEN`, because crates.io
//! serves trusted publisher entries to owners alone. It proves that an entry
//! names the repository and the workflow file `release_workflow` names.
//!
//! `release` runs the checks `release_checks` names as its proof ([`prove`]),
//! because registry state is all that can change between the merge and the
//! release.
//!
//! Both apply the existence proof to crates whose [`Origin`] is
//! [`Origin::DefaultBranch`]. A crate added only in the checked commit
//! ([`Origin::PullRequest`]) or added to a workspace after the current tag
//! ([`Origin::PostTagMember`]) passes with a notice to run `verctl release
//! bootstrap` once it lands or at the next version bump.
//!
//! `registry` also limits a standalone package that crates.io lacks to the
//! version where it starts, `0.0.0`, which `verctl release --new`
//! publishes. A member of a shared-version group first publishes at the
//! group's version and is exempt.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;
use toml_edit::{DocumentMut, Item};
use verctl_core::bump;
use verctl_core::config::{Config, ReleaseCheck};
use verctl_core::registry_token::{NewCrates, OWNER};
use verctl_git as git;
use verctl_github::Repo;
use verctl_registry::{self as registry, Check, GithubConfig, TrustedUpload};

use crate::gate::{self, Gate};
use crate::publisher::Upload;
use crate::{forge, publish, publisher, trust_check};

/// Where a crate originates relative to the default branch and its last
/// tagged release.
///
/// Closed set: every checked crate either existed on the default branch before
/// or at the current tag, joined a Cargo workspace on the default branch after
/// that tag, or exists only on the checked branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    /// Present on the default branch at or before the current tagged release,
    /// or standalone on the default branch: expected on crates.io.
    DefaultBranch,
    /// Present on the default branch, but added to a Cargo workspace after the
    /// current version tag: ships at the next version bump.
    PostTagMember,
    /// Introduced only in the checked commit or pull request: needs bootstrap
    /// after landing.
    PullRequest,
}

/// A crate the repository uploads to crates.io.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Crate {
    /// The crate name, as its manifest spells it.
    pub name: String,
    /// Where this crate originates relative to the default branch.
    pub origin: Origin,
    /// The logins its package expects among the owners, or `None` when the
    /// package has no owner proof ([`Config::owners_of`]).
    pub owners: Option<Vec<String>>,
    /// The version its upload sends.
    pub version: String,
    /// Whether the crate is its package's only upload, as opposed to a member
    /// of a workspace package, whose version its group shares.
    pub standalone: bool,
}

/// Every crate an `Upload` of `config` sends to crates.io, in upload order:
/// each member of a workspace package, and each other package whose
/// registry check reads crates.io. A package that uploads nothing is left
/// out.
///
/// The default branch resolves from `candidates` as [`git::default_tip`]
/// resolves it, and only when there is a crate to place.
///
/// # Errors
///
/// Returns an error when [`publish::plan`] or [`publisher::uploads`] fails,
/// when the default branch does not resolve, or when a manifest cannot be
/// read in the working tree or parsed at the default branch's tip.
pub fn crates(config: &Config, root: &Path, candidates: &[String]) -> Result<Vec<Crate>> {
    let planned = publish::plan(config, root)?;
    let mut found = Vec::new();
    for (spec, entry) in config.packages.iter().zip(&planned.packages) {
        if entry.argv.is_empty() {
            continue;
        }
        let on_crates_io: Vec<(String, Upload)> = publisher::uploads(config, spec, root, entry)?
            .into_iter()
            .filter_map(|upload| match &upload.check {
                Check::CratesIo { name } => Some((name.clone(), upload)),
                Check::Query { argv: _, dir: _ } | Check::Unchecked => None,
            })
            .collect();
        if on_crates_io.is_empty() {
            continue;
        }
        let standalone = publisher::workspace_members(config, spec, root)?.is_none();
        for (name, upload) in on_crates_io {
            found.push((name, upload, standalone, config.owners_of(spec)));
        }
    }
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let tip = git::default_tip(root, candidates)?;
    found
        .into_iter()
        .map(|(name, upload, standalone, owners)| {
            let origin = if on_default_branch(root, &tip, &upload.manifest, &name)? {
                Origin::DefaultBranch
            } else {
                Origin::PullRequest
            };
            Ok(Crate {
                origin,
                name,
                owners: owners.map(<[String]>::to_vec),
                version: upload.version,
                standalone,
            })
        })
        .collect()
}

/// Whether commit `tip` has `manifest`, a path in the working tree, and its
/// `package.name` there is `name`. A crate the pull request renames is not on
/// the default branch under its new name.
fn on_default_branch(root: &Path, tip: &str, manifest: &Path, name: &str) -> Result<bool> {
    let manifest = manifest
        .canonicalize()
        .with_context(|| format!("resolve {}", manifest.display()))?;
    let Some(raw) = git::file_at(root, tip, &manifest)? else {
        return Ok(false);
    };
    let document = raw
        .parse::<DocumentMut>()
        .with_context(|| format!("{} at the default branch {tip}", manifest.display()))?;
    Ok(document
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(Item::as_str)
        == Some(name))
}

/// The crates of `config` against the default branch, fetched first as
/// `check versions` fetches it, and the repository they release from.
///
/// # Errors
///
/// Returns an error under the conditions of [`crates`], when the default
/// branch cannot be fetched, or when the repository does not resolve.
pub(crate) fn crates_from_env(config: &Config, root: &Path) -> Result<(Vec<Crate>, Option<Repo>)> {
    let fetch = git::FetchDefault::from_env();
    for branch in git::comparison_branches() {
        git::ensure_comparable(root, &branch, &fetch)?;
    }
    let crates = crates(config, root, &git::release_branch_candidates())?;
    if crates.is_empty() {
        return Ok((crates, None));
    }
    Ok((crates, Some(forge::repo(root)?)))
}

/// `check registry`: each crate of `config` against the crates.io API at
/// `api`, which needs no token. It fetches and resolves the default branch as
/// `check versions` does, and reads the repository from
/// [`crate::forge::repo`]. The report contains no gate: the command adds it
/// with [`crate::gate::check`].
///
/// # Errors
///
/// Returns an error under the conditions of [`crates`] and [`prove_registry`],
/// when the default branch cannot be fetched, or when the repository does not
/// resolve.
pub fn registry(config: &Config, root: &Path, api: &str) -> Result<Report> {
    match crates_from_env(config, root)? {
        (crates, Some(repository)) => prove_registry(&crates, api, &repository, &NewCrates::Off),
        (_, None) => Ok(Report {
            crates: Vec::new(),
            gate: None,
        }),
    }
}

/// `check registry` with its [`Gate`] attached.
///
/// When `gate` is [`Gate::Open`], `pending` returns the exact set of
/// workspace crate names absent from their package's already-tagged release
/// commit. Rows with [`Origin::DefaultBranch`] in that set cannot run
/// `verctl release bootstrap` until the next Version PR bumps the version, so
/// they reclassify to [`Origin::PostTagMember`] and downgrade from
/// [`State::Missing`] to [`State::New`]. Rows already marked
/// [`Origin::PullRequest`] keep that origin.
///
/// Every other missing crate (standalone packages, `0.0.0` workspace members,
/// and crates present at the tagged commit) stays [`Origin::DefaultBranch`]
/// and [`State::Missing`].
///
/// # Errors
///
/// Returns an error under the conditions of [`registry()`] and
/// [`crate::gate::check`].
pub fn registry_with_gate(
    config: &Config,
    config_path: &Path,
    root: &Path,
    api: &str,
    settings: &gate::Settings<'_>,
) -> Result<Report> {
    let (crates, repository) = crates_from_env(config, root)?;
    let mut report = match repository {
        Some(ref repo) => prove_registry(&crates, api, repo, &NewCrates::Off)?,
        None => Report {
            crates: Vec::new(),
            gate: None,
        },
    };
    let (gate, post_tag_members) = gate::check_for_registry(config, config_path, root, settings)?;
    if matches!(gate, Gate::Open) && !post_tag_members.is_empty() {
        downgrade_unbootstrappable_workspace_members(&mut report, &post_tag_members);
    }
    Ok(Report {
        gate: Some(gate),
        ..report
    })
}

fn downgrade_unbootstrappable_workspace_members(
    report: &mut Report,
    post_tag_members: &BTreeSet<String>,
) {
    for row in &mut report.crates {
        if row.origin == Origin::DefaultBranch && post_tag_members.contains(&row.name) {
            row.origin = Origin::PostTagMember;
            if row.state == State::Missing {
                row.state = State::New;
            }
        }
    }
}

/// The `registry` proof of each of `crates` against the crates.io API at
/// `api`, with `repository` as the source trusted publishing should name.
///
/// A crate crates.io lacks that `new_crates` allows, as a run of `release
/// --new` creates it, passes with a notice. The `0.0.0` rule still fails a
/// standalone package off `0.0.0`.
///
/// # Errors
///
/// Returns an error when an owners or versions request fails, as described
/// for [`registry::crates_io_user_owners`].
pub fn prove_registry(
    crates: &[Crate],
    api: &str,
    repository: &Repo,
    new_crates: &NewCrates,
) -> Result<Report> {
    let slug = slug(repository);
    let mut rows = Vec::with_capacity(crates.len());
    for listed in crates {
        let state = match registry::crates_io_user_owners(api, &listed.name)? {
            None if listed.standalone && !bump::unreleased(&listed.version) => State::NotAtZero {
                version: listed.version.clone(),
            },
            None if new_crates.allows(&listed.name) => State::Creates,
            None if listed.origin == Origin::DefaultBranch => State::Missing,
            None => State::New,
            Some(found) => {
                let lacking = listed.owners.as_ref().map_or_else(Vec::new, |expected| {
                    expected
                        .iter()
                        .filter(|login| {
                            !found.iter().any(|owner| owner.eq_ignore_ascii_case(login))
                        })
                        .cloned()
                        .collect()
                });
                State::Present {
                    expected: listed.owners.clone(),
                    owners: found,
                    lacking,
                    trusted: Evidence::of(
                        registry::crates_io_newest_trust(api, &listed.name)?,
                        &slug,
                    ),
                }
            }
        };
        rows.push(Row {
            name: listed.name.clone(),
            origin: listed.origin,
            state,
        });
    }
    Ok(Report {
        crates: rows,
        gate: None,
    })
}

/// The release proof: each of `checks` against the crates.io API at `api`,
/// in the order [`ReleaseCheck::ALL`] declares them.
///
/// `registry` runs as `check registry` does, and a crate crates.io lacks that
/// `new_crates` allows, as a run of `release --new` creates it, passes with a
/// notice.
/// `trust` runs as `check trust`
/// does when `owner_token` has an owner's token, and is skipped otherwise,
/// because a release under trusted publishing contains no such token. Both read
/// the crates and the default branch once. With nothing to run, it reads
/// nothing.
///
/// # Errors
///
/// Returns an error under the conditions of [`registry()`] and
/// [`trust_check::check`].
pub fn prove(
    config: &Config,
    root: &Path,
    api: &str,
    checks: &[ReleaseCheck],
    owner_token: Option<&str>,
    new_crates: &NewCrates,
) -> Result<Proof> {
    let listed = |check| checks.contains(&check);
    let token = owner_token.filter(|_| listed(ReleaseCheck::Trust));
    let trust_skipped = listed(ReleaseCheck::Trust) && token.is_none();
    if !listed(ReleaseCheck::Registry) && token.is_none() {
        return Ok(Proof {
            registry: None,
            trust: None,
            trust_skipped,
        });
    }
    let (crates, repository) = crates_from_env(config, root)?;
    let registry = match (&repository, listed(ReleaseCheck::Registry)) {
        (Some(repository), true) => Some(prove_registry(&crates, api, repository, new_crates)?),
        (None, true) => Some(Report {
            crates: Vec::new(),
            gate: None,
        }),
        (_, false) => None,
    };
    let trust = match (&repository, token) {
        (Some(repository), Some(token)) => Some(trust_check::prove(
            &crates,
            api,
            token,
            repository,
            &config.release_workflow,
            new_crates,
        )?),
        (None, Some(_)) => Some(trust_check::Report::Set {
            repository: None,
            workflow: config.release_workflow.clone(),
            crates: Vec::new(),
        }),
        (_, None) => None,
    };
    Ok(Proof {
        registry,
        trust,
        trust_skipped,
    })
}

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
            } => crates.iter().all(|row| {
                matches!(
                    row.state,
                    trust_check::State::Missing
                        | trust_check::State::New
                        | trust_check::State::Creates
                        | trust_check::State::Trusted
                )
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
        self.crates.iter().filter_map(Row::failure).collect()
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
    /// Why this crate failed, or `None` when it passed.
    #[must_use]
    pub fn failure(&self) -> Option<String> {
        match &self.state {
            State::Missing => Some(bootstrap_fix(&self.name)),
            State::NotAtZero { version } => Some(zero_fix(&self.name, version)),
            State::Present {
                owners,
                lacking,
                expected: _,
                trusted: _,
            } if !lacking.is_empty() => Some(format!(
                "{name}: lacks owner {lacking} on crates.io, which lists {found}; add it with `cargo owner --add`, or change owners in .ctl/ver.yaml",
                name = self.name,
                lacking = lacking.join(", "),
                found = if owners.is_empty() {
                    "no user owner".to_owned()
                } else {
                    owners.join(", ")
                },
            )),
            State::New
            | State::Creates
            | State::Present {
                owners: _,
                expected: _,
                lacking: _,
                trusted: _,
            } => None,
        }
    }

    /// What passed without being proven, or `None`.
    #[must_use]
    pub fn notice(&self) -> Option<String> {
        match &self.state {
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
            } => Some(format!(
                "{name}: owner proof skipped; set owners in .ctl/ver.yaml to prove them",
                name = self.name
            )),
            State::Missing
            | State::NotAtZero { version: _ }
            | State::Present {
                owners: _,
                expected: _,
                lacking: _,
                trusted: _,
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
    /// crates.io lacks a crate only the checked commit adds, or a post-tag
    /// workspace member: the check passes, and the crate needs its bootstrap
    /// once it lands or at the next version bump.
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
    },
}

/// How a crate's newest version reached crates.io, against the repository
/// the check runs in. It never fails the check.
///
/// Not `#[non_exhaustive]`, for the reason [`State`] gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "via", rename_all = "kebab-case")]
pub enum Evidence {
    /// Trusted publishing from this repository.
    ThisRepository {
        /// The `owner/name` crates.io recorded.
        repository: String,
    },
    /// Trusted publishing from another GitHub repository.
    OtherRepository {
        /// The `owner/name` crates.io recorded.
        repository: String,
    },
    /// Trusted publishing from a GitLab project.
    #[serde(rename = "gitlab")]
    GitLab {
        /// The project path crates.io recorded.
        project_path: String,
    },
    /// Not through trusted publishing.
    Untrusted,
}

impl Evidence {
    /// `upload` against `slug`, compared without case as GitHub compares
    /// names.
    fn of(upload: TrustedUpload, slug: &str) -> Self {
        match upload {
            TrustedUpload::GitHub { repository } if repository.eq_ignore_ascii_case(slug) => {
                Self::ThisRepository { repository }
            }
            TrustedUpload::GitHub { repository } => Self::OtherRepository { repository },
            TrustedUpload::GitLab { project_path } => Self::GitLab { project_path },
            TrustedUpload::Untrusted => Self::Untrusted,
        }
    }

    /// The evidence in a few words: `trusted from <repository>`, `gitlab`,
    /// or `not trusted`.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::ThisRepository { repository } | Self::OtherRepository { repository } => {
                format!("trusted from {repository}")
            }
            Self::GitLab { project_path: _ } => "gitlab".to_owned(),
            Self::Untrusted => "not trusted".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_gate_downgrades_only_post_tag_members_from_missing_to_new() {
        let mut report = Report {
            crates: vec![
                Row {
                    name: "demo-core".to_owned(),
                    origin: Origin::DefaultBranch,
                    state: State::Missing,
                },
                Row {
                    name: "tagged-member".to_owned(),
                    origin: Origin::DefaultBranch,
                    state: State::Missing,
                },
                Row {
                    name: "standalone".to_owned(),
                    origin: Origin::DefaultBranch,
                    state: State::Missing,
                },
                Row {
                    name: "pr-only".to_owned(),
                    origin: Origin::PullRequest,
                    state: State::New,
                },
            ],
            gate: None,
        };
        let post_tag_members = BTreeSet::from(["demo-core".to_owned(), "pr-only".to_owned()]);
        downgrade_unbootstrappable_workspace_members(&mut report, &post_tag_members);
        assert_eq!(report.crates[0].origin, Origin::PostTagMember);
        assert_eq!(report.crates[0].state, State::New);
        assert_eq!(report.crates[1].origin, Origin::DefaultBranch);
        assert_eq!(report.crates[1].state, State::Missing);
        assert_eq!(report.crates[2].origin, Origin::DefaultBranch);
        assert_eq!(report.crates[2].state, State::Missing);
        assert_eq!(report.crates[3].origin, Origin::PullRequest);
        assert_eq!(report.crates[3].state, State::New);
    }
}
