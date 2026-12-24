//! The `registry` and `trust` checks: what crates.io must have before a
//! release uploads anything.
//!
//! `registry` needs no token for its crate proofs. For each crate the
//! repository publishes to crates.io, it proves that the crate exists and
//! lists every login `owners` expects. As evidence and not as proof, it
//! reports how the newest version reached crates.io.
//!
//! The command adds the release gate of [`gate`] to the report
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
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use toml_edit::DocumentMut;
use verctl_core::bump;
use verctl_core::config::{Config, ReleaseCheck};
use verctl_core::registry_token::NewCrates;
use verctl_git::{self as git, FetchDefault};
use verctl_github::Repo;
use verctl_registry::{self as registry, Check, PublishAccess};

use crate::first_publish::TrustpubPolicy;
use crate::gate::{self, Gate};
use crate::publisher::Upload;
use crate::trust_check::{self, Report as TrustReport};
use crate::{forge, pending, publish, publisher};

mod proof;
mod trustpub;

pub use proof::{Proof, ProofRow, Report, Row, State};
pub(crate) use proof::{bootstrap_fix, bootstrap_notice, names, slug};
pub(crate) use trustpub::trustpub_only_fix;
pub use trustpub::{Evidence, TrustpubOnly};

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
    /// Whether `.config/ver.toml` requires crates.io `trustpub_only = true` for
    /// this crate (default `true`).
    pub trusted_publishing_only: bool,
}

/// Every crate an `Upload` of `config` sends to crates.io, in upload order:
/// each member of a workspace package, and each other package whose
/// registry check reads crates.io. A package that uploads nothing is left
/// out.
///
/// Uses `root.join(config::FILE)` as the configuration path checked on the
/// default branch; see [`crates_at`] for a custom config path.
///
/// The default branch resolves from `candidates` as [`git::default_tip`]
/// resolves it, and only when there is a crate to place.
///
/// # Errors
///
/// Returns an error when [`publish::plan`] or [`publisher::uploads`] fails,
/// when the default branch does not resolve, or when a manifest or config
/// cannot be read in the working tree or parsed at the default branch's tip.
pub fn crates(config: &Config, root: &Path, candidates: &[String]) -> Result<Vec<Crate>> {
    crates_at(config, &forge::default_config_path(root)?, root, candidates)
}

/// Like [`crates`], checking `config_path` at the default branch's tip to
/// determine whether each package was already published under verctl there.
///
/// # Errors
///
/// Returns an error under the conditions of [`crates`].
pub fn crates_at(
    config: &Config,
    config_path: &Path,
    root: &Path,
    candidates: &[String],
) -> Result<Vec<Crate>> {
    struct Candidate<'a> {
        spec_path: PathBuf,
        name: String,
        upload: Upload,
        standalone: bool,
        owners: Option<&'a [String]>,
        trusted_publishing_only: bool,
    }

    let planned = publish::plan(config, root)?;
    let mut found = Vec::new();
    for entry in &planned.packages {
        let spec = config.find(&entry.name)?;
        if entry.argv.is_empty() {
            continue;
        }
        let on_crates_io: Vec<(String, Upload)> = publisher::uploads(config, spec, root, entry)?
            .into_iter()
            .filter_map(|upload| match &upload.check {
                Check::CratesIo { name } => Some((name.clone(), upload)),
                Check::Npm {
                    registry: _,
                    name: _,
                }
                | Check::Query { argv: _, dir: _ }
                | Check::Unchecked => None,
            })
            .collect();
        if on_crates_io.is_empty() {
            continue;
        }
        let spec_path = normalize_rel(&spec.path);
        let standalone = publisher::workspace_members(config, spec, root)?.is_none();
        let trusted_publishing_only = config.trusted_publishing_only_of(spec);
        for (name, upload) in on_crates_io {
            found.push(Candidate {
                spec_path: spec_path.clone(),
                name,
                upload,
                standalone,
                owners: config.owners_of(spec),
                trusted_publishing_only,
            });
        }
    }
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let tip = git::default_tip(root, candidates)?;
    let tip_packages = published_config_at_tip(root, &tip, config_path)?;
    found
        .into_iter()
        .map(|candidate| {
            let configured_on_tip = tip_packages
                .as_ref()
                .is_none_or(|paths| paths.contains(&candidate.spec_path));
            let origin = if configured_on_tip
                && on_default_branch(root, &tip, &candidate.upload.manifest, &candidate.name)?
            {
                Origin::DefaultBranch
            } else {
                Origin::PullRequest
            };
            Ok(Crate {
                origin,
                name: candidate.name,
                owners: candidate.owners.map(<[String]>::to_vec),
                version: candidate.upload.version,
                standalone: candidate.standalone,
                trusted_publishing_only: candidate.trusted_publishing_only,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct TipConfig {
    #[serde(default)]
    packages: Vec<TipPackage>,
}

#[derive(Deserialize)]
struct TipPackage {
    path: PathBuf,
    #[serde(default)]
    publisher: Option<String>,
}

fn normalize_rel(path: &Path) -> PathBuf {
    path.components()
        .filter(|component| *component != Component::CurDir)
        .collect()
}

/// Normalized manifest paths of packages whose publisher is not `"none"` in
/// `config_path` at commit `tip`, or `None` when `config_path` does not exist
/// on disk (synthetic in-memory callers). When `config_path` exists locally
/// but is absent at `tip`, returns an empty set so every crate classifies as
/// [`Origin::PullRequest`].
fn published_config_at_tip(
    root: &Path,
    tip: &str,
    config_path: &Path,
) -> Result<Option<BTreeSet<PathBuf>>> {
    if !config_path.exists() {
        return Ok(None);
    }
    let config_path = config_path
        .canonicalize()
        .with_context(|| format!("resolve {}", config_path.display()))?;
    let Some((found, input)) = forge::config_input_at(root, &config_path, tip)? else {
        return Ok(Some(BTreeSet::new()));
    };
    let tip_config: TipConfig = input
        .parse()
        .with_context(|| format!("the packages of {} at commit {tip}", found.display()))?;
    let paths = tip_config
        .packages
        .into_iter()
        .filter(|package| package.publisher.as_deref() != Some("none"))
        .map(|package| normalize_rel(&package.path))
        .collect();
    Ok(Some(paths))
}

/// Whether commit `tip` has `manifest`, a path in the working tree, as a
/// publishable crate whose `package.name` is `name`. A crate the pull request
/// renames, or switches off `publish = false` / `publish = []`, is not
/// publishable on the default branch under that name.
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
    Ok(pending::publishable_package_name(&document).as_deref() == Some(name))
}

/// The crates of `config` against the default branch, fetched first as
/// `check versions` fetches it, and the repository they release from.
///
/// # Errors
///
/// Returns an error under the conditions of [`crates`], when the default
/// branch cannot be fetched, or when the repository does not resolve.
pub(crate) fn crates_from_env(
    config: &Config,
    config_path: &Path,
    root: &Path,
) -> Result<(Vec<Crate>, Option<Repo>)> {
    let fetch = FetchDefault::from_env();
    for branch in git::comparison_branches() {
        git::ensure_comparable(root, &branch, &fetch)?;
    }
    let crates = crates_at(config, config_path, root, &git::release_branch_candidates())?;
    if crates.is_empty() {
        return Ok((crates, None));
    }
    Ok((crates, Some(forge::repo(root)?)))
}

/// `check registry`: each crate of `config` against the crates.io API at
/// `api`, which needs no token. It fetches and resolves the default branch as
/// `check versions` does, and reads the repository from
/// [`forge::repo`]. The report contains no gate: the command adds it
/// with [`gate::check`].
///
/// # Errors
///
/// Returns an error under the conditions of [`crates`] and [`prove_registry`],
/// when the default branch cannot be fetched, or when the repository does not
/// resolve.
pub fn registry(config: &Config, root: &Path, api: &str) -> Result<Report> {
    match crates_from_env(config, &forge::default_config_path(root)?, root)? {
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
/// When `gate` is [`Gate::Repairing`], the pull request is a verified
/// release-plumbing repair that unblocks an incomplete release.
/// Missing default-branch crates awaiting bootstrap downgrade to
/// [`State::New`] with a notice instead of blocking the repair.
/// Real registry defects (missing owners, unprotected `trustpub_only`, or
/// standalone crates off `0.0.0`) still fail.
///
/// Every other missing crate (standalone packages, `0.0.0` workspace members,
/// and crates present at the tagged commit) stays [`Origin::DefaultBranch`]
/// and [`State::Missing`].
///
/// # Errors
///
/// Returns an error under the conditions of [`registry()`] and
/// [`gate::check`].
pub fn registry_with_gate(
    config: &Config,
    config_path: &Path,
    root: &Path,
    api: &str,
    settings: &gate::Settings<'_>,
) -> Result<Report> {
    let (crates, repository) = crates_from_env(config, config_path, root)?;
    let mut report = match repository {
        Some(ref repo) => prove_registry(&crates, api, repo, &NewCrates::Off)?,
        None => Report {
            crates: Vec::new(),
            gate: None,
        },
    };
    let (gate, post_tag_members) = gate::check_for_registry(config, config_path, root, settings)?;
    match &gate {
        Gate::Open if !post_tag_members.is_empty() => {
            downgrade_post_tag_workspace_members(&mut report, &post_tag_members);
        }
        Gate::Repairing { pending: _ } => {
            downgrade_missing_crates_for_repair(&mut report);
        }
        Gate::Open
        | Gate::Blocked { pending: _ }
        | Gate::Advisory { pending: _ }
        | Gate::Bypassed { pending: _ }
        | Gate::Unavailable { reason: _ } => {}
    }
    Ok(Report {
        gate: Some(gate),
        ..report
    })
}

fn downgrade_post_tag_workspace_members(report: &mut Report, post_tag_members: &BTreeSet<String>) {
    for row in &mut report.crates {
        if row.origin == Origin::DefaultBranch && post_tag_members.contains(&row.name) {
            row.origin = Origin::PostTagMember;
            if row.state == State::Missing {
                row.state = State::New;
            }
        }
    }
}

fn downgrade_missing_crates_for_repair(report: &mut Report) {
    for row in &mut report.crates {
        if row.state == State::Missing {
            row.state = State::New;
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
                let access = registry::crates_io_trustpub_only(api, &listed.name)?
                    .unwrap_or(PublishAccess::AllowTokens);
                let policy = if listed.trusted_publishing_only {
                    TrustpubPolicy::Enforce
                } else {
                    TrustpubPolicy::Skip
                };
                State::Present {
                    expected: listed.owners.clone(),
                    owners: found,
                    lacking,
                    trusted: Evidence::of(
                        registry::crates_io_newest_trust(api, &listed.name)?,
                        &slug,
                    ),
                    trustpub_only: TrustpubOnly::classify(access, policy),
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
    prove_at(
        config,
        &forge::default_config_path(root)?,
        root,
        api,
        checks,
        owner_token,
        new_crates,
    )
}

pub(crate) fn prove_at(
    config: &Config,
    config_path: &Path,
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
    let (crates, repository) = crates_from_env(config, config_path, root)?;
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
        (None, Some(_)) => Some(TrustReport::Set {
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

#[cfg(test)]
mod tests;
