//! Publish the versions already on HEAD and open a GitHub Release.
//!
//! How each package is published comes from `[publishers.*]`.
//! Cargo and bun are stock recipes, and other stacks work as well.
//! How tags are named comes from `[tags].template`; see [`tags_for`].

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use bok::{Builder, EnumStr, With};
use serde::Serialize;
use verctl_core::{
    bump,
    config::Config,
    graph,
    registry_token::{self, NewCrates, RegistryToken},
};
use verctl_git as git;
use verctl_github::ReleaseList;
use verctl_registry::{self as registry, CratesIo};

use crate::{
    Writes,
    pending::{self, Assets, pending},
    publisher,
    registry_check::{Proof, ProofRow},
    release,
    steps::StepRow,
};

mod assets;
mod bootstrap_defer;
mod burst;
mod dry_run;
mod hooks;
mod npm_auth;
mod prepare;
mod steps;
mod tags;
mod upload;

use assets::{DeclaredAssets, asset_files, declared_assets, still_lacking, upload_declared_assets};
#[cfg(test)]
use assets::{assets_of, lacking};
use bootstrap_defer::{complete_or_defer, eligible_stage_uploads, stage_drafts_for_bootstrap};
pub(crate) use burst::{BootstrapWait, BurstHandling};
#[cfg(test)]
use burst::{already_published, rate_limited};
#[cfg(test)]
use dry_run::at_head;
use dry_run::{dry_run_of, stage_dry_run};
pub(crate) use hooks::run_before_hook;
pub use hooks::{HookPackage, PACKAGES_ENV};
use hooks::{maybe_run_after, maybe_run_before};
pub use prepare::full_history;
use prepare::{Gate, Preparation, ReleaseContext, prove_version_commit, read_release};
pub use tags::tags_for;
pub(crate) use tags::{tags_for_in, zero_tags};
#[cfg(test)]
use upload::publish_checked;
use upload::{Uploaded, record_stop, run_uploads};

/// How long one package upload may run.
pub const PUBLISH_TIMEOUT: Duration = Duration::from_mins(10);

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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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

impl Row {
    pub(crate) fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        via: impl Into<String>,
        note: Option<String>,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            via: via.into(),
            note,
        }
    }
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
    let order = graph::publish_order(config, root)?;
    let mut packages = Vec::with_capacity(order.len());
    for index in order {
        let Some(spec) = config.packages.get(index) else {
            continue;
        };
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
        let workdir = git::workdir_covering(root);
        let roots = workdir.as_deref().map(|repo| (root, repo));
        tags_for_in(config, &released, roots)?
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
    Ok(run_pending()
        .config(config)
        .config_path(config_path)
        .root(root)
        .mode(mode)
        .scope(&Scope::default())
        .allow(Allow::default())
        .crates_io(CratesIo::PUBLIC)
        .call()?
        .published)
}

/// The proofs a run may go past, each refused unless the operator allows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, With)]
#[bok(const)]
pub struct Allow {
    /// Publish when `.github/workflows/` at HEAD differs from the default
    /// branch's tip.
    pub workflow_change: bool,
    /// Publish from a commit the default branch does not contain.
    pub off_default_branch: bool,
}

/// What a `release` run leaves out, declares, or starts, beyond the packages
/// HEAD contains.
#[derive(Debug, Clone, Default, PartialEq, Eq, With)]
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
    /// proof passes such a crate with a notice, and a crates.io package at
    /// `0.0.0` (standalone or Cargo workspace) that crates.io lacks joins the
    /// plan.
    pub new_crates: NewCrates,
    /// When the only release-proof failures are crates missing from crates.io,
    /// stage declared assets onto the mutable draft Release at HEAD without
    /// creating a tag, and report [`Outcome::AwaitingBootstrap`].
    /// When OIDC trusted publishing is available, also publish eligible
    /// existing crates.io prerequisites first.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, EnumStr)]
#[bok(rename_all = "kebab-case", copy)]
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
        self.as_str()
    }

    /// The flag that allows it.
    pub(super) const fn flag(self) -> &'static str {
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
    /// HEAD, created no tag, and waits for first-publish bootstrap of the
    /// missing crates.
    /// Any eligible existing crates.io prerequisites were published when an
    /// OIDC trusted-publishing token was set.
    AwaitingBootstrap,
    /// The run created and registered any missing crates it could with the
    /// registry token, deferred existing `trustpub_only` crates (and their
    /// workspace dependents) to OIDC CI, and left the draft Release
    /// unpublished with no tag.
    DeferredToOidc,
}

/// What a publish run did.
#[derive(Debug, Clone, PartialEq, Eq, Builder)]
#[bok(no_to_builder)]
#[non_exhaustive]
pub struct Run {
    /// Whether there was anything to release.
    pub outcome: Outcome,
    /// The packages and Releases this run handled.
    #[bok(default)]
    pub published: Summary,
    /// The proofs the operator allowed this run to go past.
    #[bok(default)]
    pub allowed: Vec<Exemption>,
    /// Published, immutable Releases that lack declared assets and can take
    /// none.
    #[bok(default)]
    pub shortfalls: Vec<pending::Shortfall>,
    /// One warning per Release that still lacks a declared asset after this
    /// run's uploads, such as `draft <url> lacks packslip.sigstore.json`. A
    /// draft that lacks one stays a draft, with no tag, for a rerun to finish.
    #[bok(default)]
    pub warnings: Vec<String>,
    /// What the release proof found beyond a pass: its notices, the checks it
    /// skipped, and, in a dry run only, its failures. A run that created a
    /// crate leaves out that crate's `registry` notices, which it resolved.
    /// Empty when the run found nothing to release, which runs no proof.
    #[bok(default)]
    pub proof: Vec<ProofRow>,
    /// The release proof of a real run that released, so a caller that
    /// resolves more of its notices reports the rest. `None` otherwise.
    pub checked: Option<Proof>,
    /// The crates the run created with the registry token, or, in a dry run,
    /// would create, by the name crates.io knows them.
    #[bok(default)]
    pub created: Vec<String>,
    /// The crates missing from crates.io that caused this run to stage the
    /// draft Release and stop with [`Outcome::AwaitingBootstrap`].
    #[bok(default)]
    pub awaiting_bootstrap: Vec<String>,
    /// Lifecycle steps evaluated during this release (`verify` and `released`).
    #[bok(default)]
    pub steps: Vec<StepRow>,
}

/// Shared inputs for [`run_pending_with_burst`].
#[derive(Builder)]
#[bok(no_to_builder)]
pub(crate) struct PendingRun<'a> {
    pub(crate) config: &'a Config,
    pub(crate) config_path: &'a Path,
    pub(crate) root: &'a Path,
    pub(crate) mode: Writes,
    pub(crate) scope: &'a Scope,
    pub(crate) allow: Allow,
    pub(crate) registry_token: Option<&'a RegistryToken>,
    pub(crate) crates_io: CratesIo<'a>,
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
/// A package at `0.0.0` needs no changelog section or declared binary assets.
/// It is released only as [`pending::pending`] describes: a crates.io package
/// (standalone or Cargo workspace) listed at `0.0.0` without a tag, or, with
/// `scope.new_crates`, one crates.io lacks. Its tag renders over that package
/// alone (`zero_tags`).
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
/// `crates_io` ([`crate::registry_check::prove`]). `trust` runs only with its
/// owner's token.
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
#[bok::builder]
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
    let inputs = PendingRun {
        config,
        config_path,
        root,
        mode,
        scope,
        allow,
        registry_token,
        crates_io,
    };
    run_pending_with_burst(&inputs, &mut BurstHandling::release_only())
}

/// Whether any package declared in `config` uploads to crates.io.
///
/// Used by `status --github-output` so the reusable release workflow enables
/// crates.io OIDC trusted publishing automatically when the repository
/// publishes crates and skips it otherwise, and by `release` to refuse static
/// crates.io API tokens in CI.
///
/// # Errors
///
/// Returns an error when the publish plan or a package's uploads cannot be
/// resolved.
pub fn has_crates_io_uploads(config: &Config, root: &Path) -> Result<bool> {
    if config.packages.is_empty() {
        return Ok(false);
    }
    let planned = plan(config, root)?;
    planned_has_crates_io(config, root, &planned)
}

fn planned_has_crates_io(config: &Config, root: &Path, planned: &Plan) -> Result<bool> {
    for entry in &planned.packages {
        if entry.argv.is_empty() {
            continue;
        }
        let spec = config.find(&entry.name)?;
        let uploads = publisher::uploads(config, spec, root, entry)?;
        if uploads
            .iter()
            .any(|upload| matches!(upload.check, registry::Check::CratesIo { name: _ }))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Like [`run_pending`], with configurable handling for crates.io
/// `429 Too Many Requests` burst limits during `release bootstrap`.
pub(crate) fn run_pending_with_burst(
    inputs: &PendingRun<'_>,
    burst: &mut BurstHandling<'_>,
) -> Result<Run> {
    let PendingRun {
        config,
        config_path,
        root,
        mode,
        scope,
        allow,
        registry_token,
        crates_io,
    } = *inputs;
    if scope.new_crates.is_on() {
        registry_token::refuse_ci_new_crates()?;
    }
    let planned = plan(config, root)?;
    if !scope.releases_only && planned_has_crates_io(config, root, &planned)? {
        registry_token::refuse_ci_static_crates_io_token(registry_token)?;
    }
    let declared = declared_assets(config, root, scope)?;
    full_history(root)?;
    let allowed = prove_version_commit(config, root, &planned, allow)?;
    let token = release::resolve_token()?;
    let release_list = ReleaseList::default();
    let assets = if scope.skip_assets { Assets::Skip } else { Assets::Include };
    let pending = pending()
        .config(config)
        .config_path(config_path)
        .root(root)
        .token(&token)
        .assets(assets)
        .declared_assets(&scope.declared_assets)
        .maybe_registry_token(registry_token)
        .crates_io_index(crates_io.index)
        .new_crates(&scope.new_crates)
        .list(&release_list)
        .call()?;
    let gate = Gate {
        allowed,
        token,
        release_list,
        pending,
    };
    let prepared = read_release(inputs, &planned, gate)?;
    let (reads, write_mode) = match prepared {
        Preparation::Stopped(run) => return Ok(*run),
        Preparation::Ready(reads) => (*reads, WriteMode::Release),
        Preparation::StageForBootstrap(reads) => (*reads, WriteMode::StageForBootstrap),
    };
    if mode.is_dry_run() {
        return Ok(match write_mode {
            WriteMode::StageForBootstrap => stage_dry_run(reads, registry_token, scope),
            WriteMode::Release => dry_run_of(reads, &declared),
        });
    }
    match write_mode {
        WriteMode::StageForBootstrap => apply_staged(inputs, reads, &declared, burst),
        WriteMode::Release => apply_release(inputs, reads, &declared, burst),
    }
}

#[derive(Clone, Copy)]
enum WriteMode {
    Release,
    StageForBootstrap,
}

fn run_pre_upload_gates(
    inputs: &PendingRun<'_>,
    uploads: &[(&Entry, Vec<publisher::Upload>)],
    hook_packages: &[HookPackage],
    step_plan: Option<&steps::ReleaseStepPlan>,
) -> Result<Vec<StepRow>> {
    let mut executed = Vec::new();
    if let Some(plan) = step_plan {
        executed.extend(plan.run_verify(inputs.config, inputs.root)?);
    }
    maybe_run_before(inputs, uploads, hook_packages)?;
    Ok(executed)
}

fn apply_staged(
    inputs: &PendingRun<'_>,
    reads: ReleaseContext<'_>,
    declared: &DeclaredAssets,
    burst: &mut BurstHandling<'_>,
) -> Result<Run> {
    let ReleaseContext {
        token,
        repo,
        head,
        uploads,
        already,
        hook_packages,
        step_plan,
        tags,
        allowed,
        shortfalls,
        proof,
    } = reads;
    let files = asset_files(&tags, declared, inputs.scope.assets_dir.as_deref())?;
    let owed: Vec<Vec<String>> = tags
        .iter()
        .map(|tag| still_lacking(tag, declared, &files))
        .collect();
    let stage_uploads = eligible_stage_uploads(
        &uploads,
        &proof.missing_crates(),
        inputs.registry_token,
        inputs.scope,
    );
    let executed_steps = if stage_uploads.is_empty() {
        Vec::new()
    } else {
        run_pre_upload_gates(inputs, &stage_uploads, &hook_packages, step_plan.as_ref())?
    };
    let drafts = tags
        .iter()
        .map(|tag| tag.open(&token, &repo, &head, declared))
        .collect::<Result<Vec<_>>>()?;
    upload_declared_assets(&token, &repo, &tags, &drafts, declared, &files)?;
    let session = bootstrap_defer::DraftSession {
        token: &token,
        repo: &repo,
        head: &head,
        tags: &tags,
        declared,
    };
    let (packages, upload_warnings) = if stage_uploads.is_empty() {
        (already, Vec::new())
    } else {
        let uploaded = run_uploads(inputs, stage_uploads, step_plan.as_ref(), burst)
            .map_err(|stopped| record_stop(&token, &repo, &tags, &drafts, stopped))?;
        (
            already.into_iter().chain(uploaded.packages).collect(),
            uploaded.warnings,
        )
    };
    let bootstrap_defer::StagedDrafts {
        releases,
        mut warnings,
        awaiting_bootstrap,
        proof,
    } = stage_drafts_for_bootstrap(&session, drafts, &owed, &proof)?;
    warnings.extend(upload_warnings);
    Ok(Run {
        outcome: Outcome::AwaitingBootstrap,
        published: Summary { packages, releases },
        allowed,
        shortfalls,
        warnings,
        proof,
        checked: None,
        created: Vec::new(),
        awaiting_bootstrap,
        steps: executed_steps,
    })
}

fn apply_release(
    inputs: &PendingRun<'_>,
    reads: ReleaseContext<'_>,
    declared: &DeclaredAssets,
    burst: &mut BurstHandling<'_>,
) -> Result<Run> {
    let ReleaseContext {
        token,
        repo,
        head,
        uploads,
        already,
        hook_packages,
        step_plan,
        tags,
        allowed,
        shortfalls,
        proof,
    } = reads;
    let files = asset_files(&tags, declared, inputs.scope.assets_dir.as_deref())?;
    let owed: Vec<Vec<String>> = tags
        .iter()
        .map(|tag| still_lacking(tag, declared, &files))
        .collect();
    let mut executed_steps =
        run_pre_upload_gates(inputs, &uploads, &hook_packages, step_plan.as_ref())?;
    let drafts = tags
        .iter()
        .map(|tag| tag.open(&token, &repo, &head, declared))
        .collect::<Result<Vec<_>>>()?;
    upload_declared_assets(&token, &repo, &tags, &drafts, declared, &files)?;
    let session = bootstrap_defer::DraftSession {
        token: &token,
        repo: &repo,
        head: &head,
        tags: &tags,
        declared,
    };
    let Uploaded {
        packages: lines,
        created,
        deferred,
        warnings: mut upload_warnings,
    } = run_uploads(inputs, uploads, step_plan.as_ref(), burst)
        .map_err(|stopped| record_stop(&token, &repo, &tags, &drafts, stopped))?;
    maybe_run_after(inputs, &session, &drafts, &deferred, &hook_packages)?;
    let packages = already.into_iter().chain(lines).collect();
    let (outcome, completion) = complete_or_defer(&session, drafts, &owed, &deferred)?;
    upload_warnings.extend(completion.warnings);
    if outcome == Outcome::Released
        && let Some(plan) = step_plan.as_ref()
    {
        executed_steps.extend(plan.run_released(inputs.config, inputs.root)?);
    }
    Ok(Run {
        outcome,
        published: Summary {
            packages,
            releases: completion.releases,
        },
        allowed,
        shortfalls,
        warnings: upload_warnings,
        proof: proof.rows_after(&created, &[]),
        checked: Some(proof),
        created,
        awaiting_bootstrap: Vec::new(),
        steps: executed_steps,
    })
}

impl From<&Entry> for Row {
    fn from(entry: &Entry) -> Self {
        Self::new(
            entry.name.as_str(),
            entry.version.as_str(),
            entry.label.as_str(),
            None,
        )
    }
}

#[cfg(test)]
mod tests;
