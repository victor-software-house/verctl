//! Publish the versions already on HEAD and open a GitHub Release.
//!
//! How each package is published comes from `[publishers.*]`.
//! Cargo and bun are stock recipes, and other stacks work as well.
//! How tags are named comes from `[tags].template`; see [`tags_for`].

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{env, fmt, slice, thread};

use anyhow::{Context, Result, bail, ensure};
use ctl_core::formatdoc;
use serde::Serialize;
use verctl_core::config::{Config, NAME_PLACEHOLDER, PackageSpec};
use verctl_core::cooldown::COOLDOWN_OFF;
use verctl_core::registry_token::{NewCrates, RegistryToken};
use verctl_core::{bump, http_date, process, stop};
use verctl_git as git;
use verctl_github as github;
use verctl_registry::publish::{
    PackageMetadata, PublishOutcome, crates_io_publish, read_new_crate,
};
use verctl_registry::{self as registry, CratesIo};

use crate::publisher::Upload;
use crate::rate_limit::Bucket;
use crate::registry_check::{Proof, ProofRow};
use crate::{
    Writes, assets, first_publish, forge, pending, publisher, registry_check, release, trust,
};

/// How long one package upload may run.
pub const PUBLISH_TIMEOUT: Duration = Duration::from_mins(10);

/// Safety buffer added past crates.io's refill boundary or `try again after`
/// timestamp to absorb clock skew before publishing.
const RATE_LIMIT_BUFFER: Duration = Duration::from_secs(5);

/// Maximum single wait `release bootstrap` sleeps on a `429 Too Many Requests`
/// response. crates.io's `PublishNew` bucket refills at one crate per 10
/// minutes (`rust-lang/crates.io`, `src/rate_limiter.rs`).
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_mins(30);

/// Maximum `429 Too Many Requests` retries `release bootstrap` performs for one
/// crate before stopping.
const MAX_RATE_LIMIT_RETRIES: u8 = 3;

/// Which crates.io leaky-bucket publish action an upload consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CrateSlot {
    /// First-time creation of a new crate (`PublishNew`: 5 / 10m).
    New,
    /// New version of an existing crate (`PublishUpdate`: 30 / 1m).
    Update,
}

/// How `release` paces crates.io publish bursts and handles `429` or failures.
#[derive(Debug)]
pub(crate) enum BurstHandling<'a> {
    /// Standard `release`: paces `PublishUpdate` (30 / 1m) proactively for
    /// large workspaces, and fails fast on any reactive `429`.
    ReleaseOnly {
        /// Local mirror of crates.io's `PublishUpdate` leaky bucket.
        updates: Bucket,
    },
    /// `release bootstrap`: paces both `PublishNew` (5 / 10m) and
    /// `PublishUpdate` (30 / 1m) proactively, flushes trusted publishing for
    /// created crates before every wait or stop, and syncs on pre-spent `429`s.
    TrustAndWait(BootstrapWait<'a>),
}

/// Context `release bootstrap` uses to pace bursts and register trusted
/// publishing for newly created crates before waiting or stopping.
#[derive(Debug)]
pub(crate) struct BootstrapWait<'a> {
    /// The crates.io API root.
    pub(crate) api: &'a str,
    /// The owner's crates.io token with trusted-publishing scope.
    pub(crate) owner_token: &'a str,
    /// The GitHub repository trusted publishing names.
    pub(crate) repository: &'a github::Repo,
    /// The release workflow filename trusted publishing names.
    pub(crate) workflow: &'a str,
    /// Accumulated trusted-publishing registration rows across batches.
    pub(crate) trusted: &'a mut Vec<first_publish::Row>,
    /// Local mirror of crates.io's `PublishNew` leaky bucket (5 / 10m).
    pub(crate) new_crates: Bucket,
    /// Local mirror of crates.io's `PublishUpdate` leaky bucket (30 / 1m).
    pub(crate) updates: Bucket,
}

/// What `run_uploads` does after a single upload attempt fails.
enum UploadStep {
    /// Sleep for the duration (zero when already past `retry_after`) and retry
    /// the same upload.
    Retry(Duration),
    /// Stop the release and record the failure on the draft Release.
    Stop,
}

impl BootstrapWait<'_> {
    /// Register trusted publishing for every crate in `pending_trust`, append
    /// the resulting rows to `self.trusted`, and clear `pending_trust`.
    fn flush_created(&mut self, pending_trust: &mut Vec<String>) -> usize {
        if pending_trust.is_empty() {
            return 0;
        }
        let names: Vec<&str> = pending_trust.iter().map(String::as_str).collect();
        let rows = trust::add(
            &names,
            self.api,
            self.owner_token,
            self.repository,
            self.workflow,
            Writes::Apply,
        );
        let count = pending_trust.len();
        self.trusted.extend(rows);
        pending_trust.clear();
        count
    }

    const fn bucket_mut(&mut self, slot: CrateSlot) -> &mut Bucket {
        match slot {
            CrateSlot::New => &mut self.new_crates,
            CrateSlot::Update => &mut self.updates,
        }
    }
}

impl BurstHandling<'_> {
    /// Default burst handling for plain `verctl release`.
    #[must_use]
    pub(crate) const fn release_only() -> Self {
        Self::ReleaseOnly {
            updates: Bucket::publish_update(),
        }
    }

    /// Flush any newly created crates that have not yet received a trusted
    /// publisher entry.
    fn flush_created(&mut self, pending_trust: &mut Vec<String>) -> usize {
        match self {
            Self::ReleaseOnly { updates: _ } => {
                pending_trust.clear();
                0
            }
            Self::TrustAndWait(wait) => wait.flush_created(pending_trust),
        }
    }

    /// Proactively pace before starting a crates.io upload when the matching
    /// local leaky bucket is empty, flushing trusted publishing first under
    /// `release bootstrap`.
    fn before_publish(&mut self, coord: &str, slot: CrateSlot, pending_trust: &mut Vec<String>) {
        match self {
            Self::ReleaseOnly { updates } => {
                if slot != CrateSlot::Update {
                    return;
                }
                if let Some(delay) =
                    updates.wait_before_publish(SystemTime::now(), RATE_LIMIT_BUFFER)
                {
                    let wait_text = format_wait(delay);
                    let _ = writeln!(
                        io::stderr(),
                        "verctl: crates.io update burst ({burst} per {refill}) reached before {coord}; waiting {wait_text}",
                        burst = updates.burst(),
                        refill = format_wait(updates.refill()),
                    );
                    if !delay.is_zero() {
                        thread::sleep(delay);
                    }
                }
            }
            Self::TrustAndWait(wait) => {
                if wait
                    .bucket_mut(slot)
                    .wait_before_publish(SystemTime::now(), RATE_LIMIT_BUFFER)
                    .is_none()
                {
                    return;
                }
                let trusted_count = wait.flush_created(pending_trust);
                let bucket = wait.bucket_mut(slot);
                let Some(delay) = bucket.wait_before_publish(SystemTime::now(), RATE_LIMIT_BUFFER)
                else {
                    return;
                };
                let label = match slot {
                    CrateSlot::New => "new-crate",
                    CrateSlot::Update => "update",
                };
                let wait_text = format_wait(delay);
                let burst = bucket.burst();
                let refill = format_wait(bucket.refill());
                if trusted_count > 0 {
                    let _ = writeln!(
                        io::stderr(),
                        "verctl: crates.io {label} burst ({burst} per {refill}) reached before {coord}; registered trusted publishing for {trusted_count} crate(s), waiting {wait_text}",
                    );
                } else {
                    let _ = writeln!(
                        io::stderr(),
                        "verctl: crates.io {label} burst ({burst} per {refill}) reached before {coord}; waiting {wait_text}",
                    );
                }
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
            }
        }
    }

    /// Record a completed crates.io upload in the matching leaky bucket.
    fn record_published(&mut self, slot: CrateSlot) {
        let now = SystemTime::now();
        match self {
            Self::ReleaseOnly { updates } => {
                if slot == CrateSlot::Update {
                    updates.record_published(now);
                }
            }
            Self::TrustAndWait(wait) => wait.bucket_mut(slot).record_published(now),
        }
    }

    /// Handle a failed upload attempt: flush created crates under bootstrap,
    /// sync the local bucket on a pre-spent crates.io `429`, and decide whether
    /// to wait and retry or stop the run.
    fn handle_failure(
        &mut self,
        error: &anyhow::Error,
        slot: CrateSlot,
        pending_trust: &mut Vec<String>,
        attempts: u8,
    ) -> UploadStep {
        let Self::TrustAndWait(wait) = self else {
            return UploadStep::Stop;
        };
        let trusted_count = wait.flush_created(pending_trust);
        let Some(limited) = error.downcast_ref::<RateLimited>() else {
            return UploadStep::Stop;
        };
        if attempts >= MAX_RATE_LIMIT_RETRIES {
            return UploadStep::Stop;
        }
        let Some(retry_at) = limited.limit.retry_at else {
            return UploadStep::Stop;
        };
        wait.bucket_mut(slot).sync_empty(retry_at);
        let target = retry_at.checked_add(RATE_LIMIT_BUFFER).unwrap_or(retry_at);
        let remaining = target
            .duration_since(SystemTime::now())
            .unwrap_or(Duration::ZERO);
        if remaining > MAX_RATE_LIMIT_WAIT {
            return UploadStep::Stop;
        }
        let delay = if attempts > 0 {
            remaining.max(RATE_LIMIT_BUFFER)
        } else {
            remaining
        };
        let wait_text = format_wait(delay);
        if trusted_count > 0 {
            let _ = writeln!(
                io::stderr(),
                "verctl: {coord} hit crates.io rate limit ({limit}); registered trusted publishing for {trusted_count} crate(s), waiting {wait_text} before retrying",
                coord = limited.coord,
                limit = limited.limit,
            );
        } else {
            let _ = writeln!(
                io::stderr(),
                "verctl: {coord} hit crates.io rate limit ({limit}); waiting {wait_text} before retrying",
                coord = limited.coord,
                limit = limited.limit,
            );
        }
        UploadStep::Retry(delay)
    }
}

/// Format a rate-limit wait duration for stderr progress output.
fn format_wait(delay: Duration) -> String {
    let secs = delay.as_secs();
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// What `publish` will do: the packages to upload and the tags to release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Packages in config order.
    pub packages: Vec<Entry>,
    /// Tags in the order they are created.
    pub tags: Vec<TagPlan>,
}

/// One tag the release will create, and the packages whose notes fill it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagPlan {
    /// Tag name.
    pub tag: String,
    /// Release title.
    pub title: String,
    /// Packages whose notes fill this tag's Release.
    pub packages: Vec<Entry>,
}

/// A package and its version on HEAD, plus the command that uploads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Package name.
    pub name: String,
    /// Version read from the manifest.
    pub version: String,
    /// What the registry calls the package, such as `crate`.
    pub noun: String,
    /// Publisher and registry, as shown to the operator.
    pub label: String,
    /// The upload command. Empty for a `publisher: none` package, which only
    /// gets its tag and Release. Such a package never counts as shipped: with
    /// no registry to ask, an existing Release is the proof it was released.
    pub argv: Vec<String>,
}

/// What a publish run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// One line per package.
    pub packages: Vec<Row>,
    /// The Release URL for each tag, or in a dry run `would create <tag>`,
    /// `would create draft <tag>`, or `would complete <tag>`.
    pub releases: Vec<String>,
}

/// A package's row in the publish report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// Package name.
    pub name: String,
    /// Version published.
    pub version: String,
    /// Publisher and registry used.
    pub via: String,
    /// `already` when the registry had this version. `None` otherwise.
    pub note: Option<String>,
}

/// Resolve each package's version, upload command, and the tags to release.
///
/// A package at `0.0.0` gets no tag, so a new package beside a released one
/// does not break a shared `v{version}` tag (see [`bump::unreleased`]).
///
/// # Errors
///
/// Returns an error when a package's version driver cannot be resolved, its
/// manifest cannot be read, or the driver finds no version in it. It also
/// fails when no publisher resolves for a package (see
/// [`publisher::resolve`]) or when [`tags_for`] rejects the packages.
pub fn plan(config: &Config, root: &Path) -> Result<Plan> {
    let mut packages = Vec::new();
    for spec in &config.packages {
        let current = spec.current(config, root)?;
        let version = current.version;
        let (label, noun, argv) = publisher::resolve_for_version(config, spec, root, &version)?;
        packages.push(Entry {
            name: spec.name.clone(),
            version,
            noun,
            label,
            argv,
        });
    }
    let released: Vec<Entry> = packages
        .iter()
        .filter(|entry| !bump::unreleased(&entry.version))
        .cloned()
        .collect();
    let tags = if released.is_empty() && !packages.is_empty() {
        Vec::new()
    } else {
        tags_for(config, &released)?
    };
    Ok(Plan { packages, tags })
}

/// Open a draft Release per tag, publish each package, then publish the
/// drafts. A dry run makes every read and no write.
///
/// This is [`run_pending`] with assets counted toward completeness, no
/// assets directory, and no registry token, so each publisher finds its own
/// credential. It reads crates.io itself, with no owner's token, so the
/// release proof reports `trust` as skipped.
///
/// # Errors
///
/// Returns an error when [`run_pending`] fails.
pub fn run(config: &Config, config_path: &Path, root: &Path, mode: Writes) -> Result<Summary> {
    Ok(run_pending(
        config,
        config_path,
        root,
        mode,
        &Scope::default(),
        Allow::default(),
        None,
        CratesIo::PUBLIC,
    )?
    .published)
}

/// The proofs a run may go past, each refused unless the operator allows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Allow {
    /// Publish when `.github/workflows/` at HEAD differs from the default
    /// branch's tip.
    pub workflow_change: bool,
    /// Publish from a commit the default branch does not contain.
    pub off_default_branch: bool,
}

/// What a `release` run leaves out, declares, or starts, beyond the packages
/// HEAD contains.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    /// Leave declared assets out of the completeness check and out of the
    /// draft, so the draft is published without them.
    pub skip_assets: bool,
    /// The asset file names the release workflow's plan expects at HEAD. The
    /// run declares exactly these.
    /// Empty declares the targets HEAD's own config names.
    pub declared_assets: Vec<String>,
    /// Create and publish tags and Releases only. The run starts no publisher
    /// and refuses a package the registry does not list.
    pub releases_only: bool,
    /// The directory containing the tarballs `release asset` built. The run
    /// uploads from it each declared tarball the draft, or a mutable Release
    /// published at HEAD, lacks.
    /// `None` uploads nothing, and the run then fails when that Release lacks
    /// a declared tarball.
    pub assets_dir: Option<PathBuf>,
    /// The crates the run may create with the registry token when crates.io
    /// lacks them, where trusted publishing publishes the rest. The release
    /// proof passes such a crate with a notice, and a standalone package at
    /// `0.0.0` that crates.io lacks joins the plan.
    pub new_crates: NewCrates,
    /// When the only release-proof failures are crates missing from crates.io,
    /// stage declared assets onto the mutable draft Release at HEAD without
    /// publishing crates or creating a tag, and report
    /// [`Outcome::AwaitingBootstrap`].
    pub stage_missing: bool,
}

/// A proof that would have refused the run, which the operator allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Exemption {
    /// The proof the run went past.
    pub check: Check,
    /// What the proof found.
    pub reason: String,
}

/// A proof the operator can allow.
///
/// The binary prints each one through [`Check::name`] and matches none, so a
/// new variant adds no arm there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Check {
    /// `.github/workflows/` differs from the default branch's tip.
    WorkflowChange,
    /// The default branch does not contain HEAD.
    OffDefaultBranch,
}

impl Check {
    /// The name the report and the JSON use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::WorkflowChange => "workflow-change",
            Self::OffDefaultBranch => "off-default-branch",
        }
    }

    /// The flag that allows it.
    const fn flag(self) -> &'static str {
        match self {
            Self::WorkflowChange => "--allow-workflow-change",
            Self::OffDefaultBranch => "--allow-off-default-branch",
        }
    }
}

/// Whether a publish run found anything to release.
///
/// Not `#[non_exhaustive]`: the binary prints each outcome, and an exhaustive
/// match makes a new variant fail the build until it is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// Every package's registry entry, tag, Release, and counted assets
    /// already exist, so the run did nothing.
    NothingToRelease,
    /// The run released the incomplete packages HEAD has.
    Released,
    /// The run staged the mutable draft Release and its declared assets at
    /// HEAD, published no crates and created no tag, and waits for
    /// first-publish bootstrap of the missing crates.
    AwaitingBootstrap,
}

/// What a publish run did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Run {
    /// Whether there was anything to release.
    pub outcome: Outcome,
    /// The packages and Releases this run handled.
    pub published: Summary,
    /// The proofs the operator allowed this run to go past.
    pub allowed: Vec<Exemption>,
    /// Published, immutable Releases that lack declared assets and can take
    /// none.
    pub shortfalls: Vec<pending::Shortfall>,
    /// One warning per Release that still lacks a declared asset after this
    /// run's uploads, such as `draft <url> lacks packslip.sigstore.json`. A
    /// draft that lacks one stays a draft, with no tag, for a rerun to finish.
    pub warnings: Vec<String>,
    /// What the release proof found beyond a pass: its notices, the checks it
    /// skipped, and, in a dry run only, its failures. A run that created a
    /// crate leaves out that crate's `registry` notices, which it resolved.
    /// Empty when the run found nothing to release, which runs no proof.
    pub proof: Vec<ProofRow>,
    /// The release proof of a real run that released, so a caller that
    /// resolves more of its notices reports the rest. `None` otherwise.
    pub checked: Option<Proof>,
    /// The crates the run created with the registry token, or, in a dry run,
    /// would create, by the name crates.io knows them.
    pub created: Vec<String>,
    /// The crates missing from crates.io that caused this run to stage the
    /// draft Release and stop with [`Outcome::AwaitingBootstrap`].
    pub awaiting_bootstrap: Vec<String>,
}

/// Release, from HEAD, every package version HEAD has whose release is
/// incomplete, whichever commit set it, and report nothing to release when
/// every release is complete.
/// A version HEAD's manifests do not contain is never released.
///
/// Every reversible step comes first, so a failed upload leaves no tag:
///
/// 1. Each tag gets a draft Release at HEAD, with no tag. A draft found at
///    another commit is deleted and created again; a draft at HEAD is used. A
///    tag that exists must name HEAD.
/// 2. Each declared tarball the draft, or a mutable Release published at HEAD,
///    lacks is uploaded to it from `scope.assets_dir`.
/// 3. Each package is published to its registry, in config order, and a version
///    the registry lists is skipped.
/// 4. Each draft is published, which creates its tag at HEAD.
/// 5. Each tag is read until it names HEAD.
///
/// GitHub is read for every tag, and every declared tarball is found, before
/// the run writes anything.
/// A Release already published at HEAD gets neither step 1 nor step 4.
/// A mutable one takes the declared tarballs it lacks in step 2, and an
/// immutable one takes none.
///
/// With `scope.skip_assets`, declared assets do not count toward completeness.
/// `scope.declared_assets` names the assets the run declares, and
/// `scope.releases_only` keeps every publisher from starting.
/// A package at `0.0.0` needs no changelog section, and is released only as
/// [`pending::pending`] describes: a standalone crate that crates.io lists
/// without a tag, or, with `scope.new_crates`, one that crates.io lacks. Its
/// tag renders over that package alone (`zero_tags`).
/// A dry run takes this path through every read and stops before the first
/// write: no draft, asset upload, registry upload or tag step.
/// It needs a GitHub token for those reads and no registry or owner token.
/// It fails where the run would, with the same message.
/// The one difference is a failed release proof: the dry run lists it in
/// [`Run::proof`] beside the packages still to release, and runs no
/// later read.
/// It does not look for the declared tarballs, which only an upload needs.
///
/// Before any publisher, tag, or Release call, the run proves HEAD in two
/// ways:
///
/// - The default branch contains it.
/// - Its `.github/workflows/` matches the tip of the default branch.
///
/// `allow` lets the run go past either.
/// [`Run::allowed`] lists each one the run goes past.
///
/// Once the plan finds something left to release, and before the first
/// write, the run proves what can change on the registry after the merge:
/// each check `release_checks` names, against the crates.io API in
/// `crates_io` ([`registry_check::prove`]). `trust` runs only with its owner's
/// token.
///
/// A failed check stops the run before the draft, with nothing published. A
/// complete release runs no proof. The completeness check and the check
/// after each upload read the crates.io index in `crates_io`.
///
/// # Errors
///
/// Returns an error when:
///
/// - The plan cannot be resolved.
/// - A changelog lacks the heading for a package version.
/// - A proof refuses or cannot run, or a check of the release proof fails.
/// - No token is set.
/// - A registry or GitHub lookup fails.
/// - The release plan names a commit other than HEAD.
/// - A tag, or a published Release, is at a commit other than HEAD.
/// - A declared tarball is neither on the draft nor in `scope.assets_dir`.
/// - A draft, asset, publisher, or tag step fails.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one input of the release; a struct would be built once per call"
)]
pub fn run_pending(
    config: &Config,
    config_path: &Path,
    root: &Path,
    mode: Writes,
    scope: &Scope,
    allow: Allow,
    registry_token: Option<&RegistryToken>,
    crates_io: CratesIo<'_>,
) -> Result<Run> {
    run_pending_with_burst(
        config,
        config_path,
        root,
        mode,
        scope,
        allow,
        registry_token,
        crates_io,
        &mut BurstHandling::release_only(),
    )
}

/// Like [`run_pending`], with configurable handling for crates.io
/// `429 Too Many Requests` burst limits during `release bootstrap`.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one input of the release; a struct would be built once per call"
)]
pub(crate) fn run_pending_with_burst(
    config: &Config,
    config_path: &Path,
    root: &Path,
    mode: Writes,
    scope: &Scope,
    allow: Allow,
    registry_token: Option<&RegistryToken>,
    crates_io: CratesIo<'_>,
    burst: &mut BurstHandling<'_>,
) -> Result<Run> {
    let planned = plan(config, root)?;
    let declared = declared_assets(config, root, scope)?;
    full_history(root)?;
    let allowed = prove_version_commit(config, root, &planned, allow)?;
    let token = release::resolve_token()?;
    let release_list = github::ReleaseList::default();
    let assets = if scope.skip_assets {
        pending::Assets::Skip
    } else {
        pending::Assets::Include
    };
    let pending = pending::pending(
        config,
        config_path,
        root,
        &token,
        assets,
        &scope.declared_assets,
        registry_token,
        crates_io.index,
        &scope.new_crates,
        &release_list,
    )?;
    let gate = Gate {
        allowed,
        token,
        release_list,
        pending,
    };
    let prepared = read_release(config, root, &planned, scope, crates_io, mode, gate)?;
    let (reads, staging) = match prepared {
        Preparation::Stopped(run) => return Ok(*run),
        Preparation::Ready(reads) => (*reads, false),
        Preparation::StageForBootstrap(reads) => (*reads, true),
    };
    if mode.is_dry_run() {
        return Ok(if staging {
            stage_dry_run(reads, &declared)
        } else {
            dry_run_of(reads, &declared)
        });
    }
    let ReleaseContext {
        token,
        repo,
        head,
        uploads,
        already,
        tags,
        allowed,
        shortfalls,
        proof,
    } = reads;
    let files = asset_files(&tags, &declared, scope.assets_dir.as_deref())?;
    let owed: Vec<Vec<String>> = tags
        .iter()
        .map(|tag| still_lacking(tag, &declared, &files))
        .collect();
    let drafts = tags
        .iter()
        .map(|tag| tag.open(&token, &repo, &head, &declared))
        .collect::<Result<Vec<_>>>()?;
    upload_declared_assets(&token, &repo, &tags, &drafts, &declared, &files)?;
    if staging {
        return stage_drafts_for_bootstrap(
            &token, &repo, drafts, &owed, already, allowed, shortfalls, &proof,
        );
    }
    let Uploaded {
        packages: lines,
        created,
        warnings: mut upload_warnings,
    } = match run_uploads(uploads, registry_token, crates_io, &scope.new_crates, burst) {
        Ok(uploaded) => uploaded,
        Err(stopped) => return Err(record_stop(&token, &repo, &tags, &drafts, stopped)),
    };
    let packages = already.into_iter().chain(lines).collect();
    let Completion {
        releases,
        warnings: release_warnings,
    } = finish_releases(&token, &repo, &head, &tags, &declared, drafts, &owed)?;
    upload_warnings.extend(release_warnings);
    Ok(Run {
        outcome: Outcome::Released,
        published: Summary { packages, releases },
        allowed,
        shortfalls,
        warnings: upload_warnings,
        proof: proof.rows_after(&created, &[]),
        checked: Some(proof),
        created,
        awaiting_bootstrap: Vec::new(),
    })
}

/// Upload each declared asset file into the carrier draft Release.
fn upload_declared_assets(
    token: &str,
    repo: &github::Repo,
    tags: &[TagRelease],
    drafts: &[ReleaseHandle],
    declared: &DeclaredAssets,
    files: &[PathBuf],
) -> Result<()> {
    let Some((carrier, _)) = declared else {
        return Ok(());
    };
    for (tag, opened) in tags.iter().zip(drafts) {
        if tag.plan.tag == *carrier {
            for file in files {
                github::upload_to_release(token, repo, opened.id(), carrier, file)?;
            }
        }
    }
    Ok(())
}

/// Report the staged draft Releases without publishing any crate or creating
/// any tag, so the operator can run `verctl release bootstrap` locally and
/// finalize the exact same mutable draft into the one immutable Release.
#[expect(
    clippy::too_many_arguments,
    reason = "collects the release context fields into the final staged Run report"
)]
fn stage_drafts_for_bootstrap(
    token: &str,
    repo: &github::Repo,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
    already: Vec<Row>,
    allowed: Vec<Exemption>,
    shortfalls: Vec<pending::Shortfall>,
    proof: &Proof,
) -> Result<Run> {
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

/// What a run's last step did to each Release.
struct Completion {
    /// The URL of each Release published, or already published.
    releases: Vec<String>,
    /// One warning per Release that lacks a declared asset.
    warnings: Vec<String>,
}

/// Publish each draft whose declared assets are all uploaded, which creates
/// its tag, and read each tag until it names `head`.
///
/// A draft that still lacks a declared asset, `owed` at its position, stays a
/// draft with no tag, and its warning names it. A published Release that lacks
/// one is warned about the same way, since it can still take the asset.
fn finish_releases(
    token: &str,
    repo: &github::Repo,
    head: &str,
    tags: &[TagRelease],
    declared: &DeclaredAssets,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
) -> Result<Completion> {
    let mut releases = Vec::with_capacity(tags.len());
    let mut warnings = Vec::new();
    let mut drafts_left = Vec::new();
    for ((tag, opened), owed) in tags.iter().zip(drafts).zip(owed) {
        if owed.is_empty() {
            releases.push(tag.publish(token, repo, head, declared, opened)?);
            continue;
        }
        match opened {
            ReleaseHandle::Published { url, id: _ } => {
                warnings.push(format!("release {url} lacks {}", owed.join(", ")));
                releases.push(url);
            }
            ReleaseHandle::Draft(id) => {
                let url = github::release_url(token, repo, id)?;
                warnings.push(format!("draft {url} lacks {}", owed.join(", ")));
                drafts_left.push(tag.plan.tag.as_str());
            }
        }
    }
    for tag in tags
        .iter()
        .filter(|tag| !drafts_left.contains(&tag.plan.tag.as_str()))
    {
        github::prove_tag(token, repo, &tag.plan.tag, head, &github::TAG_PROOF_DELAYS)?;
    }
    Ok(Completion { releases, warnings })
}

/// What a run has found before its proofs and reads: the allowed proofs, the
/// GitHub token, the Releases list its lookups share, and the pending plan.
struct Gate {
    allowed: Vec<Exemption>,
    token: String,
    release_list: github::ReleaseList,
    pending: pending::Plan,
}

/// Everything a run reads before its first write, once every proof passed.
struct ReleaseContext<'a> {
    token: String,
    repo: github::Repo,
    head: String,
    uploads: Vec<(&'a Entry, Vec<Upload>)>,
    already: Vec<Row>,
    tags: Vec<TagRelease>,
    allowed: Vec<Exemption>,
    shortfalls: Vec<pending::Shortfall>,
    proof: Proof,
}

/// The end of a run's reads.
enum Preparation<'a> {
    /// A run that ends here: nothing to release, or a dry run whose release
    /// proof failed.
    Stopped(Box<Run>),
    /// A run that goes on to its writes.
    Ready(Box<ReleaseContext<'a>>),
    /// A run with `--stage-missing` whose only proof failures are crates
    /// missing from crates.io: stage the mutable draft Release and its assets,
    /// publish no crates or tag, and report [`Outcome::AwaitingBootstrap`].
    StageForBootstrap(Box<ReleaseContext<'a>>),
}

/// The reads a run makes after its pending plan and before its first write:
/// the release proof, the commit, the uploads and the Release of each tag.
/// A real run stops at a failed proof with an error, and a dry run returns
/// it as the report.
fn read_release<'a>(
    config: &'a Config,
    root: &Path,
    planned: &'a Plan,
    scope: &Scope,
    crates_io: CratesIo<'_>,
    mode: Writes,
    gate: Gate,
) -> Result<Preparation<'a>> {
    let Gate {
        allowed,
        token,
        release_list,
        pending,
    } = gate;
    if pending.is_empty() {
        let run = nothing_to_release(allowed, pending.shortfalls);
        return Ok(Preparation::Stopped(Box::new(run)));
    }
    let proof = release_proof(config, root, crates_io, &scope.new_crates)?;
    let failures = proof.failures();
    let stage_for_bootstrap =
        !failures.is_empty() && scope.stage_missing && proof.only_missing_crates();
    if !failures.is_empty() && !stage_for_bootstrap {
        ensure!(
            mode.is_dry_run(),
            "the release proof failed, and nothing was published:\n{}",
            failures.join("\n")
        );
        let run = proof_failed(planned, pending, allowed, &proof);
        return Ok(Preparation::Stopped(Box::new(run)));
    }
    let head = git::head_sha(root)?;
    let here = at_head(&pending, &head)?;
    let selected = selected_packages(config, planned, here);
    let (uploads, already) = gather_uploads(config, root, here, &selected, scope, &head)?;
    let repo = forge::repo(root)?;
    let zero_plans = zero_tags(config, &selected_zero(&selected))?;
    let tags = planned
        .tags
        .iter()
        .chain(&zero_plans)
        .filter(|tag| {
            tag.packages.iter().any(|named| {
                here.packages
                    .iter()
                    .any(|package| package.name == named.name)
            })
        })
        .map(|tag| TagRelease::read(config, root, &token, &repo, tag, &head, &release_list))
        .collect::<Result<Vec<_>>>()?;
    let context = Box::new(ReleaseContext {
        token,
        repo,
        head,
        uploads,
        already,
        tags,
        allowed,
        shortfalls: pending.shortfalls,
        proof,
    });
    if stage_for_bootstrap {
        Ok(Preparation::StageForBootstrap(context))
    } else {
        Ok(Preparation::Ready(context))
    }
}

/// The packages of `config` that `here` has, with their plan entries.
fn selected_packages<'a>(
    config: &'a Config,
    planned: &'a Plan,
    here: &pending::Commit,
) -> Vec<(&'a PackageSpec, &'a Entry)> {
    config
        .packages
        .iter()
        .zip(&planned.packages)
        .filter(|(_, entry)| {
            here.packages
                .iter()
                .any(|package| package.name == entry.name)
        })
        .collect()
}

/// The entries among `selected` at `0.0.0`, whose tags [`zero_tags`] renders.
fn selected_zero<'a>(selected: &[(&PackageSpec, &'a Entry)]) -> Vec<&'a Entry> {
    selected
        .iter()
        .map(|(_, entry)| *entry)
        .filter(|entry| bump::unreleased(&entry.version))
        .collect()
}

/// The release proof of `config`: each check `release_checks` names, against
/// the crates.io API in `crates_io`, with its owner's token for `trust`.
fn release_proof(
    config: &Config,
    root: &Path,
    crates_io: CratesIo<'_>,
    new_crates: &NewCrates,
) -> Result<Proof> {
    registry_check::prove(
        config,
        root,
        crates_io.api,
        &config.release_checks,
        crates_io.owner_token,
        new_crates,
    )
}

/// The uploads of each package at HEAD, and the lines of those already listed.
type Gathered<'a> = (Vec<(&'a Entry, Vec<Upload>)>, Vec<Row>);

/// The uploads of the packages at HEAD, and a line for each one the registry
/// already lists, which runs no upload again.
///
/// With `scope.releases_only`, a package that still needs an upload fails the
/// run before any publisher starts.
fn gather_uploads<'a>(
    config: &Config,
    root: &Path,
    here: &pending::Commit,
    selected: &[(&PackageSpec, &'a Entry)],
    scope: &Scope,
    head: &str,
) -> Result<Gathered<'a>> {
    let mut uploads = Vec::new();
    let mut already = Vec::new();
    for (spec, entry) in selected {
        if !entry.argv.is_empty() && listed(here, &entry.name) {
            already.push(Row {
                note: Some("already".to_owned()),
                ..Row::from(*entry)
            });
            continue;
        }
        ensure!(
            !scope.releases_only || entry.argv.is_empty(),
            "{name} {version} is not on its registry, and --releases-only starts no publisher; run verctl release without it at {head}",
            name = entry.name,
            version = entry.version,
        );
        let runs = if entry.argv.is_empty() {
            Vec::new()
        } else {
            publisher::uploads(config, spec, root, entry)?
        };
        uploads.push((*entry, runs));
    }
    Ok((uploads, already))
}

/// A run that found nothing to release.
fn nothing_to_release(allowed: Vec<Exemption>, shortfalls: Vec<pending::Shortfall>) -> Run {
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
    }
}

/// Whether `pending` found the version of `name` already uploaded, so a run
/// that only has the Release or its assets left, such as a draft to publish,
/// runs no upload for it.
fn listed(here: &pending::Commit, name: &str) -> bool {
    here.packages
        .iter()
        .any(|package| package.name == name && package.listed)
}

/// An upload that failed: the package it belongs to, the stop its draft
/// records, and the error the run returns.
struct UploadFailure {
    /// The package under whose tag the draft is.
    package: String,
    stop: Box<stop::Stop>,
    error: anyhow::Error,
}

/// Outcome of [`run_uploads`]: the package lines, crates created, and any
/// registry warnings surfaced during direct HTTP uploads.
struct Uploaded {
    packages: Vec<Row>,
    created: Vec<String>,
    warnings: Vec<String>,
}

/// Run every upload, and return each package's line, or the first upload that
/// failed.
///
/// A registry rate limit is recorded as its status with the time the
/// registry gave for the next attempt. Any other failure is recorded as the
/// first line of its error.
///
/// An upload of a crate crates.io lacks, which `new_crates` allows, creates it
/// with the registry token, and its line notes that. The crates created come
/// back beside the lines, by the name crates.io knows them, whatever the note:
/// an index that already lists a crate whose owners crates.io still lacks
/// leaves it created, and in need of its entry.
fn run_uploads(
    uploads: Vec<(&Entry, Vec<Upload>)>,
    registry_token: Option<&RegistryToken>,
    crates_io: CratesIo<'_>,
    new_crates: &NewCrates,
    burst: &mut BurstHandling<'_>,
) -> Result<Uploaded, UploadFailure> {
    let mut packages = Vec::new();
    let mut created = Vec::new();
    let mut warnings = Vec::new();
    let mut pending_trust = Vec::new();
    for (entry, uploads) in uploads {
        if entry.argv.is_empty() {
            packages.push(Row::from(entry));
            continue;
        }
        for upload in uploads {
            let creating = creates(&upload, new_crates, crates_io.api).map_err(|error| {
                burst.flush_created(&mut pending_trust);
                stopped(entry, &upload, error)
            })?;
            let slot = if creating {
                CrateSlot::New
            } else {
                CrateSlot::Update
            };
            let env = registry_token.map(|token| {
                if creating {
                    token.creation_env()
                } else {
                    token.env()
                }
            });
            let is_crates_io = matches!(&upload.check, registry::Check::CratesIo { name: _ });
            let coord = format!("{}@{}", upload.name, upload.version);
            let already_listed = !matches!(&upload.check, registry::Check::Unchecked)
                && upload
                    .check
                    .lists(crates_io.index, &upload.version, env.as_slice())
                    .with_context(|| coord.clone())
                    .map_err(|error| {
                        burst.flush_created(&mut pending_trust);
                        stopped(entry, &upload, error)
                    })?;
            let note = if already_listed {
                Some("already".to_owned())
            } else {
                if is_crates_io {
                    burst.before_publish(&coord, slot, &mut pending_trust);
                }
                let uploaded = upload_one(
                    entry,
                    &upload,
                    &coord,
                    env,
                    crates_io,
                    slot,
                    burst,
                    &mut pending_trust,
                    &mut warnings,
                )?;
                if is_crates_io && uploaded.is_none() {
                    burst.record_published(slot);
                }
                uploaded
            };
            if let (true, registry::Check::CratesIo { name }) = (creating, &upload.check) {
                created.push(name.clone());
                pending_trust.push(name.clone());
            }
            let note = match note {
                None if creating => Some(CREATED.to_owned()),
                note => note,
            };
            packages.push(Row {
                name: upload.name,
                version: upload.version,
                via: entry.label.clone(),
                note,
            });
        }
    }
    burst.flush_created(&mut pending_trust);
    Ok(Uploaded {
        packages,
        created,
        warnings,
    })
}

/// Package once and upload directly via `crates-io` + `reqwest` for stock
/// crates.io uploads with a registry token, or fall back to subprocess
/// execution for custom publishers and tokenless local runs.
#[expect(
    clippy::too_many_arguments,
    reason = "shares the per-upload context from run_uploads without cloning"
)]
fn upload_one(
    entry: &Entry,
    upload: &Upload,
    coord: &str,
    env: Option<(&str, &str)>,
    crates_io: CratesIo<'_>,
    slot: CrateSlot,
    burst: &mut BurstHandling<'_>,
    pending_trust: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<Option<String>, UploadFailure> {
    if let Some(token) = direct_upload_token(upload, env) {
        let (metadata, tarball) = package_for_crates_io(upload).map_err(|error| {
            burst.flush_created(pending_trust);
            stopped(entry, upload, error)
        })?;
        let mut attempts: u8 = 0;
        return loop {
            match upload_direct(
                upload,
                coord,
                token,
                crates_io,
                &metadata,
                &tarball,
                &registry::LISTING_DELAYS,
                warnings,
            ) {
                Ok(note) => break Ok(note),
                Err(error) => match burst.handle_failure(&error, slot, pending_trust, attempts) {
                    UploadStep::Retry(delay) => {
                        attempts = attempts.saturating_add(1);
                        if !delay.is_zero() {
                            thread::sleep(delay);
                        }
                    }
                    UploadStep::Stop => break Err(stopped(entry, upload, error)),
                },
            }
        };
    }
    let mut attempts: u8 = 0;
    loop {
        let listing = if attempts == 0 {
            ListingCheck::AlreadyChecked
        } else {
            ListingCheck::CheckFirst
        };
        match publish_checked_with_listing(
            upload,
            env,
            crates_io.index,
            &registry::LISTING_DELAYS,
            listing,
        ) {
            Ok(note) => return Ok(note),
            Err(error) => match burst.handle_failure(&error, slot, pending_trust, attempts) {
                UploadStep::Retry(delay) => {
                    attempts = attempts.saturating_add(1);
                    if !delay.is_zero() {
                        thread::sleep(delay);
                    }
                }
                UploadStep::Stop => return Err(stopped(entry, upload, error)),
            },
        }
    }
}

/// Token to use for direct HTTP upload when `upload` is a stock Cargo upload
/// targeting crates.io with an environment token.
fn direct_upload_token<'a>(upload: &Upload, env: Option<(&str, &'a str)>) -> Option<&'a str> {
    if !matches!(&upload.check, registry::Check::CratesIo { name: _ }) {
        return None;
    }
    if upload.argv.first().map(String::as_str) != Some("cargo")
        || upload.argv.get(1).map(String::as_str) != Some("publish")
    {
        return None;
    }
    env.map(|(_, token)| token)
}

/// Package `upload` once with `cargo package` and read its normalized
/// `NewCrate` metadata from the produced `.crate` archive.
fn package_for_crates_io(upload: &Upload) -> Result<(PackageMetadata, PathBuf)> {
    let mut argv = upload.argv.clone();
    if let Some(sub) = argv.get_mut(1) {
        "package".clone_into(sub);
    }
    let mut package_env: Vec<(&str, &str)> = Vec::new();
    if allows_sibling_cooldown(upload) {
        package_env.push(COOLDOWN_OFF);
    }
    process::run_inherit_env(&argv, &package_env, PUBLISH_TIMEOUT)
        .with_context(|| format!("package {}@{}", upload.name, upload.version))?;
    let target_dir = cargo_target_dir(&upload.manifest)?;
    let tarball = target_dir
        .join("package")
        .join(format!("{}-{}.crate", upload.name, upload.version));
    let metadata = read_new_crate(&tarball, &upload.name, &upload.version)?;
    Ok((metadata, tarball))
}

/// Resolve Cargo's target directory for `manifest`, honoring
/// `CARGO_TARGET_DIR`.
fn cargo_target_dir(manifest: &Path) -> Result<PathBuf> {
    if let Some(dir) = env::var_os("CARGO_TARGET_DIR")
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }
    let manifest_str = manifest.to_str().context("manifest path is not UTF-8")?;
    let argv = process::argv(&[
        "cargo",
        "metadata",
        "--no-deps",
        "--format-version",
        "1",
        "--manifest-path",
        manifest_str,
    ]);
    let raw = process::run_limited(&argv, &[], Duration::from_mins(1))
        .context("cargo metadata for target_directory")?;
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).context("parse cargo metadata JSON")?;
    let dir = parsed
        .get("target_directory")
        .and_then(serde_json::Value::as_str)
        .context("cargo metadata missing target_directory")?;
    Ok(PathBuf::from(dir))
}

/// Perform one direct HTTP `PUT <api>/crates/new` upload for an already
/// packaged `.crate` archive and wait for sparse-index visibility.
#[expect(
    clippy::too_many_arguments,
    reason = "forwards the packaged crate, registry endpoints, and warning collector"
)]
fn upload_direct(
    upload: &Upload,
    coord: &str,
    token: &str,
    crates_io: CratesIo<'_>,
    metadata: &PackageMetadata,
    tarball: &Path,
    delays: &[Duration],
    warnings: &mut Vec<String>,
) -> Result<Option<String>> {
    match crates_io_publish(crates_io.api, token, metadata, tarball)? {
        PublishOutcome::Published { warnings: returned } => {
            for line in returned.messages(coord) {
                let _ = writeln!(io::stderr(), "verctl: {line}");
                warnings.push(line);
            }
            registry::wait_listed(
                &upload.check,
                crates_io.index,
                coord,
                &upload.version,
                &[],
                delays,
            )?;
            Ok(None)
        }
        PublishOutcome::AlreadyPublished => {
            registry::wait_listed(
                &upload.check,
                crates_io.index,
                coord,
                &upload.version,
                &[],
                delays,
            )?;
            Ok(Some("already".to_owned()))
        }
        PublishOutcome::RateLimited {
            retry_after,
            retry_at,
            detail: _,
        } => Err(RateLimited {
            coord: coord.to_owned(),
            limit: RateLimit {
                retry_after,
                retry_at,
            },
        }
        .into()),
    }
}

/// The note on a crate a `--new` run created.
const CREATED: &str = "created with the registry token";

/// Whether `upload` creates its crate: `new_crates` allows the crate, it goes
/// to crates.io, and crates.io has none of that name.
fn creates(upload: &Upload, new_crates: &NewCrates, api: &str) -> Result<bool> {
    match &upload.check {
        registry::Check::CratesIo { name } if new_crates.allows(name) => {
            Ok(registry::crates_io_user_owners(api, name)?.is_none())
        }
        registry::Check::CratesIo { name: _ }
        | registry::Check::Query { argv: _, dir: _ }
        | registry::Check::Unchecked => Ok(false),
    }
}

/// The stop of a failed `upload` of `entry`, and the error that failed it.
fn stopped(entry: &Entry, upload: &Upload, error: anyhow::Error) -> UploadFailure {
    let stop = error.downcast_ref::<RateLimited>().map_or_else(
        || {
            let message = format!("{error:#}");
            let cause = message.lines().next().unwrap_or_default();
            stop::Stop::new(&upload.name, &upload.version, cause, None)
        },
        |limited| {
            stop::Stop::new(
                &upload.name,
                &upload.version,
                RATE_LIMIT,
                limited.limit.retry_after.clone(),
            )
        },
    );
    UploadFailure {
        package: entry.name.clone(),
        stop: Box::new(stop),
        error,
    }
}

/// `stopped`'s error, after its stop is written into the draft of its
/// package's tag, so `status` can name the cause.
/// A Release published before the run has no draft and gets no record.
/// A failure to write the record joins the error's context and never hides
/// the upload's error.
fn record_stop(
    token: &str,
    repo: &github::Repo,
    tags: &[TagRelease],
    drafts: &[ReleaseHandle],
    stopped: UploadFailure,
) -> anyhow::Error {
    let Some((tag, ReleaseHandle::Draft(id))) = tags.iter().zip(drafts).find(|(tag, _)| {
        tag.plan
            .packages
            .iter()
            .any(|entry| entry.name == stopped.package)
    }) else {
        return stopped.error;
    };
    let written = stop::write(&tag.notes, &stopped.stop)
        .and_then(|body| github::write_draft_body(token, repo, &tag.plan.tag, *id, &body));
    match written {
        Ok(()) => stopped.error,
        Err(failed) => stopped
            .error
            .context(format!("the upload failed, and {failed:#}")),
    }
}

/// The tag that carries the declared assets, and their file names.
/// `None` when no asset target is declared or `--skip-assets` leaves them out.
type DeclaredAssets = Option<(String, Vec<String>)>;

/// The declared assets, which belong to the first package's tag, as
/// [`assets::plan`] resolves it.
/// The names are `scope.declared_assets` when the plan gave any, so a run
/// declares what the plan scheduled, and otherwise every target this
/// commit's config names.
fn declared_assets(config: &Config, root: &Path, scope: &Scope) -> Result<DeclaredAssets> {
    if scope.skip_assets || config.assets.is_none() || config.packages.is_empty() {
        return Ok(None);
    }
    let planned = assets::plan(config, root)?;
    let names: Vec<String> = if scope.declared_assets.is_empty() {
        planned
            .matrix
            .include
            .iter()
            .map(|target| target.asset.clone())
            .chain(
                planned
                    .packslip
                    .is_some()
                    .then(|| assets::BUNDLE.to_owned()),
            )
            .collect()
    } else {
        scope.declared_assets.clone()
    };
    plain_names(&names)?;
    Ok((!names.is_empty()).then_some((planned.tag, names)))
}

/// Refuse every asset name that is not a plain file name: one with a
/// directory, `..`, or a root. A run joins each name to `--assets-dir`, so
/// such a name would read a file outside it.
fn plain_names(names: &[String]) -> Result<()> {
    let refused: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| Path::new(name).file_name() != Some(OsStr::new(name)))
        .collect();
    ensure!(
        refused.is_empty(),
        "an asset name must be a plain file name, with no directory, `..`, or root: {refused}; fix --declared-assets or the asset targets",
        refused = refused.join(", ")
    );
    Ok(())
}

/// The asset names the Release for `tag` must contain before it is published.
fn assets_of<'a>(declared: &'a DeclaredAssets, tag: &str) -> &'a [String] {
    match declared {
        Some((carrier, names)) if carrier == tag => names,
        Some(_) | None => &[],
    }
}

/// The tarballs a run uploads: each declared asset that the carrier tag's
/// draft, or its mutable Release published at HEAD, lacks, as a file in
/// `dir`.
/// An immutable published Release takes none, and a stale draft is deleted,
/// so all its assets come from `dir`.
/// It is checked before the run writes anything, so a tarball that is missing
/// fails the run before the draft exists.
fn asset_files(
    tags: &[TagRelease],
    declared: &DeclaredAssets,
    dir: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let Some((carrier, names)) = declared else {
        return Ok(Vec::new());
    };
    let Some(uploaded) = tags
        .iter()
        .find(|tag| tag.plan.tag == *carrier)
        .and_then(|tag| tag.found.uploaded())
    else {
        return Ok(Vec::new());
    };
    let tarballs: Vec<String> = names
        .iter()
        .filter(|name| *name != assets::BUNDLE)
        .cloned()
        .collect();
    let mut files = lacking(&tarballs, &uploaded, dir)?;
    let owes_bundle =
        names.iter().any(|name| name == assets::BUNDLE) && !uploaded.contains(&assets::BUNDLE);
    if let Some(bundle) = dir
        .map(|dir| dir.join(assets::BUNDLE))
        .filter(|bundle| owes_bundle && bundle.is_file())
    {
        files.push(bundle);
    }
    Ok(files)
}

/// The declared assets `tag`'s Release still lacks once `files` are uploaded.
///
/// Only the packslip bundle can be among them.
/// A tarball that is neither on the Release nor in the directory fails the run
/// before it writes anything.
/// The bundle comes from the publish job's signing step, which can have
/// failed, so the run uploads what it has, leaves the draft, and warns.
/// A published immutable Release takes nothing, so it lacks nothing here, and
/// its shortfall is reported apart.
fn still_lacking(tag: &TagRelease, declared: &DeclaredAssets, files: &[PathBuf]) -> Vec<String> {
    let Some(uploaded) = tag.found.uploaded() else {
        return Vec::new();
    };
    assets_of(declared, &tag.plan.tag)
        .iter()
        .filter(|name| !uploaded.contains(&name.as_str()))
        .filter(|name| {
            !files
                .iter()
                .any(|file| file.file_name() == Some(OsStr::new(name)))
        })
        .cloned()
        .collect()
}

/// The files in `dir` for each of `names` that `uploaded` lacks.
///
/// With none lacking, `dir` is not needed. Otherwise every lacking name must
/// be a file in `dir`, and the error lists each one that is not.
fn lacking(names: &[String], uploaded: &[&str], dir: Option<&Path>) -> Result<Vec<PathBuf>> {
    let wanted: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !uploaded.contains(name))
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let Some(dir) = dir else {
        bail!(
            "the release declares {wanted}, which its Release lacks; pass --assets-dir with the tarballs release asset built, or --skip-assets to release without them",
            wanted = wanted.join(", ")
        );
    };
    let missing: Vec<&str> = wanted
        .iter()
        .copied()
        .filter(|name| !dir.join(name).is_file())
        .collect();
    ensure!(
        missing.is_empty(),
        "--assets-dir {dir} lacks {missing}, which the release declares; build them with release asset, or pass --skip-assets to release without them",
        dir = dir.display(),
        missing = missing.join(", ")
    );
    Ok(wanted.into_iter().map(|name| dir.join(name)).collect())
}

/// One tag of a run: its plan, the notes and stage its Release carries, and
/// what GitHub had for it before the run wrote anything.
struct TagRelease {
    plan: TagPlan,
    notes: String,
    stage: github::Stage,
    found: github::ExistingRelease,
}

/// A tag's Release once the run opened its draft.
enum ReleaseHandle {
    /// Published at HEAD before the run.
    Published {
        /// Its URL.
        url: String,
        /// Its id, which a mutable one takes the tarballs it lacks on.
        id: u64,
    },
    /// The id of the draft the run uploads to and publishes.
    Draft(u64),
}

impl ReleaseHandle {
    /// The id of the Release the run uploads the tarballs to.
    const fn id(&self) -> u64 {
        match self {
            Self::Published { id, url: _ } | Self::Draft(id) => *id,
        }
    }
}

impl TagRelease {
    /// Read GitHub for `plan`'s tag at `head`, with the CHANGELOG sections of
    /// its packages as the notes.
    /// A candidate's Release is a prerelease that never becomes the latest.
    /// The Releases list comes from `release_list`, which the plan already
    /// read.
    fn read(
        config: &Config,
        root: &Path,
        token: &str,
        repo: &github::Repo,
        plan: &TagPlan,
        head: &str,
        release_list: &github::ReleaseList,
    ) -> Result<Self> {
        let notes = release::notes_for(
            config,
            root,
            plan.packages
                .iter()
                .map(|entry| (entry.name.as_str(), entry.version.as_str())),
        );
        let stage = if plan
            .packages
            .iter()
            .any(|entry| publisher::prerelease_tag(&entry.version).is_some())
        {
            github::Stage::Candidate
        } else {
            github::Stage::Stable
        };
        let found = github::read_release(token, repo, &plan.tag, head, release_list)?;
        Ok(Self {
            plan: plan.clone(),
            notes,
            stage,
            found,
        })
    }

    /// The Release this tag's draft becomes, at `head`, containing the assets
    /// `declared` gives this tag.
    fn release<'b>(
        &'b self,
        head: &'b str,
        declared: &'b DeclaredAssets,
    ) -> github::NewRelease<'b> {
        github::NewRelease {
            tag: &self.plan.tag,
            name: &self.plan.title,
            body: &self.notes,
            sha: head,
            stage: self.stage,
            assets: assets_of(declared, &self.plan.tag),
        }
    }

    /// Open the draft, or keep a Release published at HEAD as it is.
    fn open(
        &self,
        token: &str,
        repo: &github::Repo,
        head: &str,
        declared: &DeclaredAssets,
    ) -> Result<ReleaseHandle> {
        match &self.found {
            github::ExistingRelease::Published(release) => Ok(ReleaseHandle::Published {
                url: release.url().to_owned(),
                id: release.id(),
            }),
            github::ExistingRelease::DraftState(draft) => {
                github::open_draft(token, repo, &self.release(head, declared), draft)
                    .map(ReleaseHandle::Draft)
            }
        }
    }

    /// Publish the draft, which creates the tag, and return the Release URL.
    fn publish(
        &self,
        token: &str,
        repo: &github::Repo,
        head: &str,
        declared: &DeclaredAssets,
        opened: ReleaseHandle,
    ) -> Result<String> {
        match opened {
            ReleaseHandle::Published { url, id: _ } => Ok(url),
            ReleaseHandle::Draft(id) => {
                github::publish_draft(token, repo, &self.release(head, declared), id)
            }
        }
    }
}

/// What a dry run reports when the release proof failed: the packages still
/// to release and the proof's rows, with no later read, since the release
/// stops at the proof too.
fn proof_failed(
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
    }
}

/// What a dry run reports from the plan [`run_pending`] built, once every
/// read has passed: the registry's versions as present, each upload it would
/// start, and for each tag the Release it would create or complete.
/// The proof's notices stay in its rows, beside the plan.
fn dry_run_of(reads: ReleaseContext<'_>, declared: &DeclaredAssets) -> Run {
    let ReleaseContext {
        token: _,
        repo: _,
        head: _,
        uploads,
        already,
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
    }
}

/// What a dry run reports when `--stage-missing` would stage drafts for
/// first-publish bootstrap instead of publishing crates or creating tags.
fn stage_dry_run(reads: ReleaseContext<'_>, declared: &DeclaredAssets) -> Run {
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
fn at_head<'a>(pending: &'a pending::Plan, head: &str) -> Result<&'a pending::Commit> {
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

/// Run one upload under its registry check, and return `already` when the
/// registry had the version.
///
/// The publisher and its registry `query` run with `registry_token`, under
/// the variable it names. A `creating` upload, one that creates its crate,
/// takes the token that creates crates where the token has two
/// ([`RegistryToken::creation_env`]).
/// No other command gets it.
///
/// With a check, the registry decides.
/// A listed version skips the publisher, and after the publisher runs the
/// version must appear within `delays`.
/// A publisher that fails with a version-exists message counts only when the
/// registry then lists the version.
/// That case is a publish the earlier check missed while the index lagged.
///
/// Without a check, a zero exit or that stderr is enough.
/// A publisher stopped by a registry rate limit fails with the time the
/// registry gives for the next attempt (see [`rate_limited`]).
///
/// Whether [`publish_checked_with_listing`] should query the registry before
/// starting the upload subprocess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListingCheck {
    /// Query the registry before publishing.
    CheckFirst,
    /// Skip the leading query because the caller already confirmed unlisted.
    AlreadyChecked,
}

/// A locked workspace member that depends on another published member of the
/// same workspace passes `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` on
/// its first and only run (see [`allows_sibling_cooldown`]).
#[cfg_attr(not(test), expect(dead_code, reason = "called by unit tests"))]
fn publish_checked(
    upload: &Upload,
    env: Option<(&str, &str)>,
    index: &str,
    delays: &[Duration],
) -> Result<Option<String>> {
    publish_checked_with_listing(upload, env, index, delays, ListingCheck::CheckFirst)
}

fn publish_checked_with_listing(
    upload: &Upload,
    env: Option<(&str, &str)>,
    index: &str,
    delays: &[Duration],
    listing: ListingCheck,
) -> Result<Option<String>> {
    let already = || Some("already".to_owned());
    let check = &upload.check;
    let coord = format!("{}@{}", upload.name, upload.version);
    let env = env.as_slice();
    if listing == ListingCheck::CheckFirst
        && !matches!(check, registry::Check::Unchecked)
        && check
            .lists(index, &upload.version, env)
            .with_context(|| coord.clone())?
    {
        return Ok(already());
    }
    let mut publish_env: Vec<(&str, &str)> = env.to_vec();
    if allows_sibling_cooldown(upload) {
        publish_env.push(COOLDOWN_OFF);
    }
    let published = process::run_inherit_env(&upload.argv, &publish_env, PUBLISH_TIMEOUT);
    let Err(error) = published else {
        if !matches!(check, registry::Check::Unchecked) {
            registry::wait_listed(check, index, &coord, &upload.version, env, delays)?;
        }
        return Ok(None);
    };
    let message = format!("{error:#}");
    if already_published(&message) {
        if !matches!(check, registry::Check::Unchecked) {
            registry::wait_listed(check, index, &coord, &upload.version, env, delays)
                .with_context(|| message.clone())?;
        }
        return Ok(already());
    }
    if let Some(limit) = rate_limited(&message) {
        return Err(RateLimited { coord, limit }.into());
    }
    Err(error).context(coord)
}

/// Whether `upload` may disable the publish-age cooldown on its single publish
/// attempt.
///
/// Cargo's `min-publish-age` already exempts every version recorded in
/// `Cargo.lock`, so under `--locked` or `--frozen` the only dependencies cargo
/// re-resolves from the registry index are path dependencies rewritten into
/// registry dependencies for published members of the same workspace.
/// Passing `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` up front when
/// `upload.workspace_deps` is non-empty and the command is locked avoids a
/// deterministic first-attempt failure on those siblings while keeping the
/// cooldown enforced for workspace leaves, standalone crates, and unlocked
/// publishers.
fn allows_sibling_cooldown(upload: &Upload) -> bool {
    !upload.workspace_deps.is_empty()
        && upload
            .argv
            .iter()
            .any(|arg| arg == "--locked" || arg == "--frozen")
}

/// The tag plans of the standalone packages at `0.0.0` that a run plans.
///
/// [`plan`] leaves such a package out of its tags, so a new package beside a
/// released one does not break a shared `v{version}` tag. Each package's tag
/// is rendered over that package alone, so another version never breaks the
/// template. Packages that render one tag share its plan.
///
/// # Errors
///
/// Returns an error when [`tags_for`] rejects a package.
pub(crate) fn zero_tags(config: &Config, entries: &[&Entry]) -> Result<Vec<TagPlan>> {
    let mut plans: Vec<TagPlan> = Vec::new();
    for entry in entries {
        for plan in tags_for(config, slice::from_ref(*entry))? {
            match plans.iter_mut().find(|known| known.tag == plan.tag) {
                Some(known) => known.packages.extend(plan.packages),
                None => plans.push(plan),
            }
        }
    }
    Ok(plans)
}

/// The cause a stop record gives for a registry rate limit.
const RATE_LIMIT: &str = "429 Too Many Requests";

/// What a registry reported when it refused an upload for its rate limit.
#[derive(Debug)]
struct RateLimit {
    /// The time it gave after "try again after", or `None` when it gave the
    /// status alone.
    retry_after: Option<String>,
    /// The parsed [`SystemTime`] of `retry_after` when it is an IMF-fixdate or
    /// RFC 2822 GMT/UTC timestamp.
    retry_at: Option<SystemTime>,
}

impl fmt::Display for RateLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.retry_after {
            Some(time) => write!(f, "try again after {time}"),
            None => f.write_str(RATE_LIMIT),
        }
    }
}

/// An upload the registry's rate limit stopped.
#[derive(Debug)]
struct RateLimited {
    /// The package and version, as `name@version`.
    coord: String,
    /// What the registry reported.
    limit: RateLimit,
}

impl fmt::Display for RateLimited {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{coord}: the registry's rate limit stopped the upload ({limit}). No tag exists until the draft Release is published, after the last upload. Rerun release then: it skips every crate the registry already lists.",
            coord = self.coord,
            limit = self.limit
        )
    }
}

impl Error for RateLimited {}

/// What a registry reported when it refused an upload for its rate limit, or
/// `None` when `message` is no rate limit.
///
/// `rust-lang/crates.io` (`src/util/errors/json.rs`, `TooManyRequests`) answers
/// with status 429 and `"Please try again after <IMF-fixdate> and see ..."`
/// linking the [rate limits] page (older responses used `" or email ..."`).
/// Parsing the IMF-fixdate prefix directly avoids depending on trailing prose.
///
/// [rate limits]: https://crates.io/docs/rate-limits
fn rate_limited(message: &str) -> Option<RateLimit> {
    let lower = message.to_ascii_lowercase();
    if !lower.contains("too many requests") {
        return None;
    }
    let marker = "try again after ";
    let Some(at) = lower.find(marker) else {
        return Some(RateLimit {
            retry_after: None,
            retry_at: None,
        });
    };
    let rest = &message[at + marker.len()..];
    if let Some((instant, matched)) = http_date::parse_prefix(rest) {
        return Some(RateLimit {
            retry_after: Some(matched.to_owned()),
            retry_at: Some(instant),
        });
    }
    let end = [" and see", " or email", "\n"]
        .iter()
        .filter_map(|stop| rest.find(stop))
        .min()
        .unwrap_or(rest.len());
    Some(RateLimit {
        retry_after: Some(rest[..end].trim().trim_end_matches('.').to_owned()),
        retry_at: None,
    })
}

impl From<&Entry> for Row {
    fn from(entry: &Entry) -> Self {
        Self {
            name: entry.name.clone(),
            version: entry.version.clone(),
            via: entry.label.clone(),
            note: None,
        }
    }
}

/// Remove a shallow clone's boundary before any history walk.
/// Verctl owns the fetch, so a depth-1 checkout still finds its version
/// commit.
///
/// # Errors
///
/// Returns an error when [`git::ensure_full_history`] fails.
pub fn full_history(root: &Path) -> Result<()> {
    git::configured_default_branch().map_or_else(
        || Ok(()),
        |branch| git::ensure_full_history(root, &branch, &git::FetchDefault::from_env()),
    )
}

/// The changelog, ancestry, and workflow proofs, which need no token. Each
/// finding the operator allowed comes back; any other refuses the run.
fn prove_version_commit(
    config: &Config,
    root: &Path,
    planned: &Plan,
    allow: Allow,
) -> Result<Vec<Exemption>> {
    release::require_changelog_versions(
        config,
        root,
        planned
            .packages
            .iter()
            .filter(|entry| !bump::unreleased(&entry.version))
            .map(|entry| (entry.name.as_str(), entry.version.as_str())),
    )?;
    if let Some(branch) = git::configured_default_branch() {
        git::ensure_origin_head(root, &branch, &git::FetchDefault::from_env())?;
    }
    let mut allowed = Vec::new();
    for (check, found, allows) in [
        (
            Check::OffDefaultBranch,
            git::off_default_history(root)?,
            allow.off_default_branch,
        ),
        (
            Check::WorkflowChange,
            git::workflows_differ(root)?,
            allow.workflow_change,
        ),
    ] {
        let Some(reason) = found else { continue };
        ensure!(
            allows,
            "release refuses this commit: {reason}; pass {flag} to release anyway",
            flag = check.flag(),
        );
        allowed.push(Exemption { check, reason });
    }
    Ok(allowed)
}

fn already_published(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("already uploaded")
        || lower.contains("already exists")
        || lower.contains("cannot be republished")
        || lower.contains("previously published")
        || lower.contains("tolerate-republish")
        || lower.contains("version already exists")
}

/// Render `[tags].template` over the packages that will ship.
///
/// A template without `{name}` names one tag for the whole release and refuses
/// when the packages do not share one version. A template with `{name}` names
/// one tag per package and refuses when two packages would render the same tag.
///
/// # Errors
///
/// Returns an error when:
///
/// - `packages` is empty.
/// - A template without `{name}` meets more than one version.
/// - A template with `{name}` renders the same tag for two packages.
/// - The template cannot be rendered.
pub fn tags_for(config: &Config, packages: &[Entry]) -> Result<Vec<TagPlan>> {
    ensure!(
        !packages.is_empty(),
        "the config declares no packages to publish"
    );
    if config.tags.uses_name() {
        return per_package_tags(config, packages);
    }
    one_shared_tag(config, packages)
}

fn one_shared_tag(config: &Config, packages: &[Entry]) -> Result<Vec<TagPlan>> {
    let template = &config.tags.template;
    let mut by_version: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in packages {
        by_version
            .entry(entry.version.as_str())
            .or_default()
            .push(entry);
    }
    if by_version.len() > 1 {
        let detail = packages
            .iter()
            .map(|entry| format!("{}@{}", entry.name, entry.version))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "tags.template {template:?} has no {NAME_PLACEHOLDER}, so it can only name one tag, but this release has more than one version: {detail}"
        );
    }
    let version = packages[0].version.as_str();
    let tag = config.tags.render(version, None)?;
    let title = packages.first().map_or_else(
        || tag.clone(),
        |entry| format!("{} {}", entry.name, entry.version),
    );
    Ok(vec![TagPlan {
        tag,
        title,
        packages: packages.to_vec(),
    }])
}

fn per_package_tags(config: &Config, packages: &[Entry]) -> Result<Vec<TagPlan>> {
    let template = &config.tags.template;
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut tags = Vec::with_capacity(packages.len());
    for entry in packages {
        let tag = config.tags.render(&entry.version, Some(&entry.name))?;
        if let Some(earlier) = seen.insert(tag.clone(), entry.name.clone()) {
            bail!(
                "tags.template {template:?} renders the same tag {tag:?} for {earlier} and {}",
                entry.name
            );
        }
        tags.push(TagPlan {
            tag,
            title: format!("{} {}", entry.name, entry.version),
            packages: vec![entry.clone()],
        });
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use indoc::indoc;
    use verctl_core::config::Config;

    use super::{Entry, already_published, tags_for};

    mod head {
        use super::super::at_head;
        use crate::pending;

        fn commit(sha: &str, name: &str, version: &str) -> pending::Commit {
            pending::Commit {
                sha: sha.into(),
                packages: vec![pending::Package {
                    name: name.into(),
                    version: version.into(),
                    listed: false,
                }],
                declared: Vec::new(),
            }
        }

        /// A run at HEAD releases the plan's commit, whichever earlier commit
        /// set the versions in it.
        #[test]
        fn the_plan_at_head_is_released() {
            let pending = pending::Plan {
                commits: vec![commit("ccc", "app", "0.2.1")],
                ..pending::Plan::default()
            };
            let here = at_head(&pending, "ccc").unwrap();
            assert_eq!(here.packages[0].name, "app");
        }

        /// A plan that names a commit other than HEAD is a bug, and the error
        /// names both.
        #[test]
        fn a_plan_that_names_another_commit_fails_loudly() {
            let pending = pending::Plan {
                commits: vec![commit("aaa", "core", "0.3.1")],
                ..pending::Plan::default()
            };
            let error = at_head(&pending, "bbb").unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains("names aaa, not HEAD bbb"), "{message}");
        }
    }

    /// Which tag a run drafts, and which assets it declares for it.
    mod declared {
        use std::fs;

        use indoc::indoc;
        use verctl_core::config::Config;

        use super::super::{Scope, assets_of, declared_assets};

        fn demo(yaml: &str) -> (tempfile::TempDir, Config) {
            let dir = tempfile::TempDir::new().unwrap();
            fs::write(
                dir.path().join("Cargo.toml"),
                indoc! {r#"
                    [package]
                    name = "demo"
                    version = "1.2.0"
                "#},
            )
            .unwrap();
            (dir, Config::parse(yaml).unwrap())
        }

        const TARGETS: &str = indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
            assets:
              darwin-arm64: {}
              linux-x64: {}
        "};

        const NO_TARGETS: &str = indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "};

        /// The declared assets belong to the first package's tag. Another tag
        /// of the same run, and a run with no target, are published at once.
        #[test]
        fn only_the_carrier_tag_is_drafted() {
            let (dir, config) = demo(TARGETS);
            let declared = declared_assets(&config, dir.path(), &Scope::default()).unwrap();
            let names = [
                "demo_1.2.0_macos_arm64.tar.gz".to_owned(),
                "demo_1.2.0_linux_x64.tar.gz".to_owned(),
            ];
            assert_eq!(assets_of(&declared, "v1.2.0"), names);
            assert_eq!(assets_of(&declared, "other@1.2.0"), Vec::<String>::new());

            let (dir, config) = demo(NO_TARGETS);
            let none = declared_assets(&config, dir.path(), &Scope::default()).unwrap();
            assert_eq!(assets_of(&none, "v1.2.0"), Vec::<String>::new());
        }

        #[test]
        fn assets_skipped_declare_nothing() {
            let (dir, config) = demo(TARGETS);
            let scope = Scope {
                skip_assets: true,
                ..Scope::default()
            };
            let declared = declared_assets(&config, dir.path(), &scope).unwrap();
            assert_eq!(assets_of(&declared, "v1.2.0"), Vec::<String>::new());
        }

        /// The error for a run that declares `name` through
        /// `--declared-assets`.
        fn refused(name: &str) -> String {
            let (dir, config) = demo(TARGETS);
            let scope = Scope {
                declared_assets: vec!["demo_1.2.0_linux_x64.tar.gz".to_owned(), name.to_owned()],
                ..Scope::default()
            };
            let error = declared_assets(&config, dir.path(), &scope).unwrap_err();
            format!("{error:#}")
        }

        #[test]
        fn a_name_with_a_parent_directory_is_refused() {
            let message = refused("../demo.tar.gz");
            assert!(message.contains(": ../demo.tar.gz;"), "{message}");
        }

        #[test]
        fn a_name_with_a_directory_is_refused() {
            let message = refused("dist/demo.tar.gz");
            assert!(message.contains(": dist/demo.tar.gz;"), "{message}");
        }

        #[test]
        fn an_absolute_name_is_refused() {
            let message = refused("/tmp/demo.tar.gz");
            assert!(message.contains(": /tmp/demo.tar.gz;"), "{message}");
        }

        #[test]
        fn a_bare_parent_is_refused() {
            let message = refused("..");
            assert!(message.contains(": ..;"), "{message}");
            assert!(!message.contains("demo_1.2.0_linux_x64"), "{message}");
        }

        /// A leg declares the plan's set instead of the targets its own config
        /// names.
        #[test]
        fn the_plans_assets_replace_the_commits_own() {
            let (dir, config) = demo(TARGETS);
            let scope = Scope {
                declared_assets: vec!["demo_1.2.0_linux_x64.tar.gz".to_owned()],
                ..Scope::default()
            };
            let declared = declared_assets(&config, dir.path(), &scope).unwrap();
            assert_eq!(
                assets_of(&declared, "v1.2.0"),
                ["demo_1.2.0_linux_x64.tar.gz".to_owned()]
            );
        }
    }

    /// Which declared tarballs a run uploads, and from where.
    mod lacking {
        use std::fs;

        use super::super::lacking;

        fn names() -> Vec<String> {
            vec!["a.tar.gz".to_owned(), "b.tar.gz".to_owned()]
        }

        /// A draft that contains every declared tarball needs no directory.
        #[test]
        fn a_draft_with_every_asset_needs_no_directory() {
            let files = lacking(&names(), &["a.tar.gz", "b.tar.gz"], None).unwrap();
            assert!(files.is_empty(), "{files:?}");
        }

        /// Only the tarballs the draft lacks come from the directory.
        #[test]
        fn only_what_the_draft_lacks_is_uploaded() {
            let dir = tempfile::TempDir::new().unwrap();
            fs::write(dir.path().join("b.tar.gz"), "b").unwrap();
            let files = lacking(&names(), &["a.tar.gz"], Some(dir.path())).unwrap();
            assert_eq!(files, [dir.path().join("b.tar.gz")]);
        }

        #[test]
        fn no_directory_names_the_flags() {
            let error = lacking(&names(), &[], None).unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains("a.tar.gz, b.tar.gz"), "{message}");
            assert!(message.contains("--assets-dir"), "{message}");
            assert!(message.contains("--skip-assets"), "{message}");
        }

        #[test]
        fn a_missing_tarball_is_named_with_the_flag() {
            let dir = tempfile::TempDir::new().unwrap();
            fs::write(dir.path().join("a.tar.gz"), "a").unwrap();
            let error = lacking(&names(), &[], Some(dir.path())).unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains("--assets-dir"), "{message}");
            assert!(message.contains("lacks b.tar.gz,"), "{message}");
        }
    }

    #[cfg(unix)]
    mod checked {
        use std::fs;
        use std::path::Path;
        use std::time::Duration;

        use indoc::{formatdoc, indoc};
        use tempfile::TempDir;
        use verctl_core::registry_token::{NewCrates, RegistryToken};
        use verctl_registry::{self as registry, CRATES_IO_INDEX, CratesIo};

        use super::super::{BurstHandling, Entry, publish_checked, rate_limited, run_uploads};
        use crate::publisher::Upload;

        const NO_WAIT: [Duration; 2] = [Duration::ZERO, Duration::ZERO];

        /// What crates.io prints for a new crate over its burst.
        const RATE_LIMITED: &str = indoc! {"
            error: failed to publish demo v0.4.6 to registry at https://crates.io

            Caused by:
              the remote server responded with an error (status 429 Too Many Requests): You have published too many new crates in a short period of time. Please try again after Sat, 19 Oct 2026 01:23:45 GMT or email help@crates.io to have your limit increased.
        "};

        /// The argv that runs `body` as a shell script written to `name`.
        ///
        /// The script runs through `sh` instead of being executed itself.
        /// Tests run in parallel, and a freshly written file can still be open
        /// in a child that another test forked.
        /// Executing it then fails with `ETXTBSY` (Text file busy).
        fn script(dir: &Path, name: &str, body: &str) -> Vec<String> {
            let path = dir.join(name);
            fs::write(&path, body).unwrap();
            vec!["sh".to_owned(), path.display().to_string()]
        }

        /// An upload under `check` whose publisher records that it ran,
        /// prints `stderr`, then exits with `code`.
        fn upload(dir: &Path, code: u8, stderr: &str, check: registry::Check) -> Upload {
            let ran = dir.join("published");
            let said = dir.join("stderr");
            fs::write(&said, stderr).unwrap();
            let argv = script(
                dir,
                "publisher",
                &formatdoc! {r#"
                    #!/bin/sh
                    touch "{ran}"
                    cat "{said}" >&2
                    exit {code}
                "#, ran = ran.display(), said = said.display()},
            );
            Upload {
                name: "demo".into(),
                version: "0.4.6".into(),
                manifest: dir.join("Cargo.toml"),
                argv,
                check,
                workspace_deps: Vec::new(),
            }
        }

        /// A query that prints the version from its `listed_after`-th call on.
        /// It counts calls in a file and exits non-zero before that.
        fn query(dir: &Path, listed_after: u32) -> registry::Check {
            let calls = dir.join("calls");
            let argv = script(
                dir,
                "query",
                &formatdoc! {r#"
                    #!/bin/sh
                    n=$(($(cat "{calls}" 2>/dev/null || echo 0) + 1))
                    echo "$n" > "{calls}"
                    if [ "$n" -ge {listed_after} ]; then
                      echo 0.4.6
                      exit 0
                    fi
                    exit 1
                "#, calls = calls.display()},
            );
            registry::Check::Query {
                argv,
                dir: dir.to_path_buf(),
            }
        }

        fn ran(dir: &Path) -> bool {
            dir.join("published").exists()
        }

        #[test]
        fn a_listed_version_skips_the_publisher() {
            let dir = TempDir::new().unwrap();
            let check = query(dir.path(), 1);
            let note = publish_checked(
                &upload(dir.path(), 0, "", check),
                None,
                CRATES_IO_INDEX,
                &NO_WAIT,
            )
            .unwrap();
            assert_eq!(note.as_deref(), Some("already"));
            assert!(!ran(dir.path()));
        }

        #[test]
        fn a_publisher_that_exits_zero_without_publishing_fails() {
            let dir = TempDir::new().unwrap();
            let check = query(dir.path(), 99);
            let error = publish_checked(
                &upload(dir.path(), 0, "", check),
                None,
                CRATES_IO_INDEX,
                &NO_WAIT,
            )
            .unwrap_err();
            assert!(ran(dir.path()));
            assert!(format!("{error:#}").contains("demo@0.4.6"), "{error:#}");
        }

        #[test]
        fn registry_metadata_that_lags_the_publish_passes() {
            let dir = TempDir::new().unwrap();
            let check = query(dir.path(), 3);
            let note = publish_checked(
                &upload(dir.path(), 0, "", check),
                None,
                CRATES_IO_INDEX,
                &NO_WAIT,
            )
            .unwrap();
            assert_eq!(note, None);
            assert!(ran(dir.path()));
        }

        #[test]
        fn a_failed_publisher_fails_without_waiting() {
            let dir = TempDir::new().unwrap();
            let check = query(dir.path(), 2);
            let error = publish_checked(
                &upload(dir.path(), 1, "", check),
                None,
                CRATES_IO_INDEX,
                &NO_WAIT,
            )
            .unwrap_err();
            assert!(format!("{error:#}").contains("demo@0.4.6"), "{error:#}");
        }

        #[test]
        fn without_a_check_a_zero_exit_publishes() {
            let dir = TempDir::new().unwrap();
            let upload = upload(dir.path(), 0, "", registry::Check::Unchecked);
            let note = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
            assert_eq!(note, None);
            assert!(ran(dir.path()));
        }

        /// The publisher and its registry query read the token from the
        /// variable the operator named.
        #[test]
        fn the_publisher_and_its_query_run_with_the_registry_token() {
            let dir = TempDir::new().unwrap();
            let seen = dir.path().join("seen");
            let queried = dir.path().join("queried");
            let argv = script(
                dir.path(),
                "publisher",
                &formatdoc! {r#"
                    #!/bin/sh
                    printf '%s' "$CARGO_REGISTRIES_DEMO_TOKEN" > "{seen}"
                "#, seen = seen.display()},
            );
            let check = registry::Check::Query {
                argv: script(
                    dir.path(),
                    "query",
                    &formatdoc! {r#"
                        #!/bin/sh
                        printf '%s' "$CARGO_REGISTRIES_DEMO_TOKEN" >> "{queried}"
                        if [ -f "{seen}" ]; then echo 0.4.6; exit 0; fi
                        exit 1
                    "#, queried = queried.display(), seen = seen.display()},
                ),
                dir: dir.path().to_path_buf(),
            };
            let upload = Upload {
                name: "demo".into(),
                version: "0.4.6".into(),
                manifest: dir.path().join("Cargo.toml"),
                argv,
                check,
                workspace_deps: Vec::new(),
            };
            let token =
                RegistryToken::resolve(Some("t0ken".into()), None, "CARGO_REGISTRIES_DEMO_TOKEN")
                    .unwrap();
            let note = publish_checked(
                &upload,
                token.as_ref().map(RegistryToken::env),
                CRATES_IO_INDEX,
                &NO_WAIT,
            )
            .unwrap();
            assert_eq!(note, None);
            assert_eq!(fs::read_to_string(&seen).unwrap(), "t0ken");
            assert_eq!(fs::read_to_string(&queried).unwrap(), "t0ken".repeat(2));
        }

        #[test]
        fn a_rate_limit_names_the_crate_and_the_retry_time() {
            let dir = TempDir::new().unwrap();
            let check = query(dir.path(), 99);
            let upload = upload(dir.path(), 101, RATE_LIMITED, check);
            let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains("demo@0.4.6"), "{message}");
            assert!(
                message.contains("try again after Sat, 19 Oct 2026 01:23:45 GMT)"),
                "{message}"
            );
            assert!(message.contains("No tag exists"), "{message}");
            assert!(
                message.contains("skips every crate the registry already lists"),
                "{message}"
            );
        }

        /// An upload of `ctl-layout` whose publisher appends the cooldown
        /// setting it runs under to `runs`, or `unset`, and exits zero under
        /// `allow`.
        fn sibling_upload(dir: &Path, workspace_deps: &[&str]) -> Upload {
            cooldown_script(dir, "ctl-layout", workspace_deps, "true")
        }

        /// Like [`sibling_upload`], except it exits 101 even under `allow`.
        fn failing_sibling_upload(dir: &Path, workspace_deps: &[&str]) -> Upload {
            cooldown_script(dir, "ctl-layout", workspace_deps, "false")
        }

        fn cooldown_script(
            dir: &Path,
            name: &str,
            workspace_deps: &[&str],
            succeeds_under_allow: &str,
        ) -> Upload {
            let mut argv = script(
                dir,
                name,
                &formatdoc! {r#"
                    #!/bin/sh
                    v="$CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE"
                    [ -n "$v" ] || v=unset
                    echo "{name}:$v" >> "{runs}"
                    if [ "$v" = allow ] && [ "{succeeds_under_allow}" = true ]; then
                      exit 0
                    fi
                    exit 101
                "#, runs = dir.join("runs").display()},
            );
            argv.push("--locked".to_owned());
            Upload {
                name: name.into(),
                version: "0.8.0-rc.2".into(),
                manifest: dir.join("Cargo.toml"),
                argv,
                check: registry::Check::Unchecked,
                workspace_deps: workspace_deps.iter().map(|dep| (*dep).to_owned()).collect(),
            }
        }

        /// The cooldown setting each run of the publisher saw, one per line.
        fn runs(dir: &Path) -> String {
            fs::read_to_string(dir.join("runs")).unwrap()
        }

        #[test]
        fn a_publisher_without_locked_keeps_cooldown_enabled() {
            let dir = TempDir::new().unwrap();
            let mut upload = sibling_upload(dir.path(), &["ctl-text"]);
            upload.argv.retain(|arg| arg != "--locked");
            let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
            assert!(
                format!("{error:#}").contains("ctl-layout@0.8.0-rc.2"),
                "{error:#}"
            );
            assert_eq!(runs(dir.path()), "ctl-layout:unset\n");
        }

        #[test]
        fn a_publisher_under_frozen_disables_cooldown_up_front_for_sibling_deps() {
            let dir = TempDir::new().unwrap();
            let mut upload = sibling_upload(dir.path(), &["ctl-text"]);
            for arg in &mut upload.argv {
                if arg == "--locked" {
                    "--frozen".clone_into(arg);
                }
            }
            let note = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
            assert_eq!(note, None);
            assert_eq!(runs(dir.path()), "ctl-layout:allow\n");
        }

        #[test]
        fn a_locked_member_with_sibling_deps_publishes_on_the_first_attempt() {
            let dir = TempDir::new().unwrap();
            let upload = sibling_upload(dir.path(), &["ctl-text"]);
            let note = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
            assert_eq!(note, None);
            assert_eq!(runs(dir.path()), "ctl-layout:allow\n");
        }

        /// A leaf crate with no workspace sibling dependency keeps cooldown on
        /// while its dependent passes `allow` on its first and only attempt.
        #[test]
        fn an_entry_disables_cooldown_only_for_members_with_workspace_deps() {
            let dir = TempDir::new().unwrap();
            let mut text_argv = script(
                dir.path(),
                "ctl-text",
                &formatdoc! {r#"
                    #!/bin/sh
                    v="$CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE"
                    [ -n "$v" ] || v=unset
                    echo "ctl-text:$v" >> "{runs}"
                    exit 0
                "#, runs = dir.path().join("runs").display()},
            );
            text_argv.push("--locked".to_owned());
            let text = Upload {
                name: "ctl-text".into(),
                version: "0.8.0-rc.2".into(),
                manifest: dir.path().join("Cargo.toml"),
                argv: text_argv,
                check: registry::Check::Unchecked,
                workspace_deps: Vec::new(),
            };
            let layout = sibling_upload(dir.path(), &["ctl-text"]);
            let entry = Entry {
                name: "ctl-core".into(),
                version: "0.8.0-rc.2".into(),
                noun: "crate".into(),
                label: "cargo".into(),
                argv: layout.argv.clone(),
            };
            let Ok(super::super::Uploaded {
                packages: lines,
                created,
                warnings: _,
            }) = run_uploads(
                vec![(&entry, vec![text, layout])],
                None,
                CratesIo::PUBLIC,
                &NewCrates::default(),
                &mut BurstHandling::release_only(),
            )
            else {
                panic!("the uploads stopped");
            };
            let names: Vec<&str> = lines.iter().map(|line| line.name.as_str()).collect();
            assert_eq!(names, ["ctl-text", "ctl-layout"]);
            assert_eq!(created, Vec::<String>::new());
            assert_eq!(runs(dir.path()), "ctl-text:unset\nctl-layout:allow\n");
        }

        #[test]
        fn a_failed_sibling_upload_stops_after_one_attempt() {
            let dir = TempDir::new().unwrap();
            let upload = failing_sibling_upload(dir.path(), &["ctl-text"]);
            let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
            assert!(
                format!("{error:#}").contains("ctl-layout@0.8.0-rc.2"),
                "{error:#}"
            );
            assert_eq!(runs(dir.path()), "ctl-layout:allow\n");
        }

        #[test]
        fn a_leaf_member_keeps_cooldown_enabled() {
            let dir = TempDir::new().unwrap();
            let upload = sibling_upload(dir.path(), &[]);
            let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
            assert!(
                format!("{error:#}").contains("ctl-layout@0.8.0-rc.2"),
                "{error:#}"
            );
            assert_eq!(runs(dir.path()), "ctl-layout:unset\n");
        }

        #[test]
        fn a_rate_limit_without_a_time_still_says_so() {
            assert_eq!(
                rate_limited("status 429 Too Many Requests")
                    .map(|limit| limit.to_string())
                    .as_deref(),
                Some("429 Too Many Requests")
            );
            assert!(rate_limited("error: token is required").is_none());
        }

        #[test]
        fn rate_limited_extracts_imf_fixdate_from_current_crates_io_wording() {
            let current = indoc! {"
                error: failed to publish demo-themes v0.2.0-rc.1 to registry at https://crates.io

                Caused by:
                  the remote server responded with an error (status 429 Too Many Requests): You have published too many new crates in a short period of time. Please try again after Wed, 02 Dec 2026 15:49:31 GMT and see https://crates.io/docs/rate-limits for more details.
            "};
            let parsed = rate_limited(current).unwrap();
            assert_eq!(
                parsed.retry_after.as_deref(),
                Some("Wed, 02 Dec 2026 15:49:31 GMT")
            );
            assert!(parsed.retry_at.is_some());
            let legacy_valid = indoc! {"
                error: failed to publish demo v0.4.6 to registry at https://crates.io

                Caused by:
                  the remote server responded with an error (status 429 Too Many Requests): You have published too many new crates in a short period of time. Please try again after Mon, 19 Oct 2026 01:23:45 GMT or email help@crates.io to have your limit increased.
            "};
            let legacy = rate_limited(legacy_valid).unwrap();
            assert_eq!(
                legacy.retry_after.as_deref(),
                Some("Mon, 19 Oct 2026 01:23:45 GMT")
            );
            assert!(legacy.retry_at.is_some());
            let bad_weekday = rate_limited(RATE_LIMITED).unwrap();
            assert_eq!(
                bad_weekday.retry_after.as_deref(),
                Some("Sat, 19 Oct 2026 01:23:45 GMT")
            );
            assert!(bad_weekday.retry_at.is_none());
        }
    }

    fn entry(name: &str, version: &str) -> Entry {
        Entry {
            name: name.into(),
            version: version.into(),
            noun: "crate".into(),
            label: "cargo".into(),
            argv: vec!["true".into()],
        }
    }

    fn config(tags: &str) -> Config {
        let body = if tags.is_empty() {
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
            "}
            .to_owned()
        } else {
            formatdoc_config(tags)
        };
        Config::parse(&body).unwrap_or_else(|error| panic!("{error:#}"))
    }

    fn formatdoc_config(tags: &str) -> String {
        use ctl_core::formatdoc;
        formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml

            tags:
              template: {tags:?}
        "}
    }

    #[test]
    fn already_uploaded_is_ok() {
        assert!(already_published(
            "crate ctl-core@0.0.1 already exists on crates.io"
        ));
        assert!(already_published("error: crate already uploaded"));
        assert!(already_published("version already exists"));
        assert!(!already_published("token is required"));
    }

    #[test]
    fn default_template_is_one_v_version_tag() {
        let planned = tags_for(&config(""), &[entry("demo", "1.2.3")]).unwrap();
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].tag, "v1.2.3");
        assert_eq!(planned[0].packages.len(), 1);
    }

    #[test]
    fn shared_version_across_packages_is_one_tag() {
        let planned = tags_for(&config(""), &[entry("a", "1.0.0"), entry("b", "1.0.0")]).unwrap();
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].tag, "v1.0.0");
        assert_eq!(planned[0].packages.len(), 2);
    }

    #[test]
    fn differing_versions_without_name_refuse() {
        let error = tags_for(&config(""), &[entry("a", "1.0.0"), entry("b", "2.0.0")])
            .expect_err("must refuse");
        let message = format!("{error:#}");
        assert!(message.contains("{name}"), "{message}");
        assert!(message.contains("a@1.0.0"), "{message}");
        assert!(message.contains("b@2.0.0"), "{message}");
    }

    #[test]
    fn per_package_template_names_each_tag() {
        let planned = tags_for(
            &config("{name}@{version}"),
            &[entry("a", "1.0.0"), entry("b", "2.0.0")],
        )
        .unwrap();
        assert_eq!(
            planned
                .iter()
                .map(|tag| tag.tag.as_str())
                .collect::<Vec<_>>(),
            ["a@1.0.0", "b@2.0.0"]
        );
        assert!(planned.iter().all(|tag| tag.packages.len() == 1));
    }

    #[test]
    fn same_version_with_name_still_one_tag_each() {
        let planned = tags_for(
            &config("{name}@{version}"),
            &[entry("a", "1.0.0"), entry("b", "1.0.0")],
        )
        .unwrap();
        assert_eq!(
            planned
                .iter()
                .map(|tag| tag.tag.as_str())
                .collect::<Vec<_>>(),
            ["a@1.0.0", "b@1.0.0"]
        );
    }

    #[test]
    fn colliding_per_package_template_refuses() {
        let error = tags_for(
            &config("{name}@{version}"),
            &[entry("dup", "1.0.0"), entry("dup", "1.0.0")],
        )
        .expect_err("same rendered tag");
        assert!(format!("{error:#}").contains("same tag"), "{error:#}");
    }
}
