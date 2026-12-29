use std::{
    env,
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use verctl_core::{
    cooldown::COOLDOWN_OFF,
    members, process,
    registry_token::{NewCrates, RegistryToken, refuse_ci_static_npm_token},
    stop::{self, Stop},
};
use verctl_github as github;
use verctl_registry::{
    self as registry, Check, CratesIo,
    npm::{NpmPublishOutcome, PackedNpmPackage, npm_publish, pack_publish_document_with},
    publish::{PackageMetadata, PublishOutcome, crates_io_publish, read_new_crate},
};

use super::{
    Entry, PUBLISH_TIMEOUT, PendingRun, Row,
    assets::{ReleaseHandle, TagRelease},
    bootstrap_defer::{DEFERRED_OIDC, UploadAction, UploadPolicy, upload_action},
    burst::{
        BurstHandling, CrateSlot, RATE_LIMIT, RateLimit, RateLimited, UploadStep,
        already_published, rate_limited,
    },
    npm_auth::{is_public_npm_registry, maybe_attach_npm_provenance, resolve_npm_token},
    steps::ReleaseStepPlan,
};
use crate::{
    publisher::{NpmAuth, NpmUpload, Upload},
    steps,
};

/// An upload that failed: the package it belongs to, the stop its draft
/// records, and the error the run returns.
pub(super) struct UploadFailure {
    /// The package under whose tag the draft is.
    package: String,
    stop: Box<Stop>,
    pub(super) error: anyhow::Error,
}

/// Outcome of [`run_uploads`]: the package lines, crates created, and any
/// registry warnings surfaced during direct HTTP uploads.
#[derive(Default)]
pub(super) struct Uploaded {
    pub(super) packages: Vec<Row>,
    pub(super) created: Vec<String>,
    pub(super) deferred: Vec<String>,
    pub(super) warnings: Vec<String>,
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
pub(super) fn run_uploads(
    inputs: &PendingRun<'_>,
    github_token: Option<&str>,
    uploads: Vec<(&Entry, Vec<Upload>)>,
    step_plan: Option<&ReleaseStepPlan>,
    burst: &mut BurstHandling<'_>,
) -> Result<Uploaded, UploadFailure> {
    let registry_token = inputs.registry_token;
    let crates_io = inputs.crates_io;
    let new_crates = &inputs.scope.new_crates;
    let mut runner = UploadRunner {
        crates_io,
        burst,
        pending_trust: Vec::new(),
        uploaded: Uploaded::default(),
    };
    let policy = UploadPolicy {
        registry_token,
        github_token,
        crates_io,
        new_crates,
    };
    for (entry, uploads) in uploads {
        if entry.argv.is_empty() {
            runner.uploaded.packages.push(Row::from(entry));
            continue;
        }
        let is_step_publish = inputs
            .config
            .find(&entry.name)
            .is_ok_and(|spec| spec.effective_publish_step(inputs.config).is_some());
        let step_dir = is_step_publish.then_some(inputs.root);
        let plan_str = step_plan.map(|plan| plan.plan_path().to_string_lossy().into_owned());
        for upload in &uploads {
            let step_target = is_step_publish
                .then(|| step_plan.map(|plan| plan.target(&entry.name, &upload.version)))
                .flatten();
            let extra_env = step_env(plan_str.as_deref(), step_target.as_ref());
            let row = runner.handle_upload(entry, upload, &policy, &extra_env, step_dir)?;
            runner.uploaded.packages.push(row);
        }
    }
    runner.flush_created();
    Ok(runner.uploaded)
}

fn step_env<'a>(
    plan_path: Option<&'a str>,
    target: Option<&'a steps::StepTarget<'a>>,
) -> Vec<(&'static str, &'a str)> {
    match (plan_path, target) {
        (Some(path), Some(target)) => steps::build_env(path, Some(target)),
        _ => Vec::new(),
    }
}

/// Shared mutable state for one sequence of package uploads.
pub(super) struct UploadRunner<'a, 'b> {
    pub(super) crates_io: CratesIo<'a>,
    pub(super) burst: &'a mut BurstHandling<'b>,
    pub(super) pending_trust: Vec<String>,
    pub(super) uploaded: Uploaded,
}

/// Per-upload environment overrides and working directory for subprocess
/// uploads (registry token plus `VERCTL_*` variables for step-based publishes).
pub(super) struct UploadEnv<'a> {
    pub(super) token: Option<(&'a str, &'a str)>,
    pub(super) registry_token: Option<&'a RegistryToken>,
    pub(super) github_token: Option<&'a str>,
    pub(super) extra: &'a [(&'static str, &'a str)],
    pub(super) dir: Option<&'a Path>,
}

impl UploadRunner<'_, '_> {
    fn flush_created(&mut self) {
        self.burst.flush_created(&mut self.pending_trust);
    }

    fn before_publish(&mut self, coord: &str, slot: CrateSlot) {
        self.burst
            .before_publish(coord, slot, &mut self.pending_trust);
    }

    fn handle_upload(
        &mut self,
        entry: &Entry,
        upload: &Upload,
        policy: &UploadPolicy<'_>,
        extra_env: &[(&'static str, &str)],
        step_dir: Option<&Path>,
    ) -> Result<Row, UploadFailure> {
        let creating = creates(upload, policy.new_crates, self.crates_io.api).map_err(|error| {
            self.flush_created();
            stopped(entry, upload, error)
        })?;
        let slot = if creating { CrateSlot::New } else { CrateSlot::Update };
        let env =
            policy.registry_token.map(
                |token| {
                    if creating { token.creation_env() } else { token.env() }
                },
            );
        let mut query_env: Vec<(&str, &str)> = env.into_iter().collect();
        query_env.extend_from_slice(extra_env);
        let is_crates_io = matches!(&upload.check, Check::CratesIo { name: _ });
        let coord = format!("{}@{}", upload.name, upload.version);
        let action = upload_action(
            upload,
            &coord,
            slot,
            &query_env,
            policy,
            &self.uploaded.deferred,
        )
        .map_err(|error| {
            self.flush_created();
            stopped(entry, upload, error)
        })?;
        let was_deferred = matches!(&action, UploadAction::DeferToOidc(_));
        let note = match action {
            UploadAction::AlreadyListed => Some("already".to_owned()),
            UploadAction::DeferToOidc(name) => {
                self.uploaded.deferred.push(name);
                Some(DEFERRED_OIDC.to_owned())
            }
            UploadAction::Publish => {
                if is_crates_io {
                    self.before_publish(&coord, slot);
                }
                let upload_env = UploadEnv {
                    token: env,
                    registry_token: policy.registry_token,
                    github_token: policy.github_token,
                    extra: extra_env,
                    dir: step_dir,
                };
                let uploaded = self.upload_one(entry, upload, &coord, &upload_env, slot)?;
                if is_crates_io && uploaded.is_none() {
                    self.burst.record_published(slot);
                }
                uploaded
            }
        };
        if !was_deferred && let (true, Check::CratesIo { name }) = (creating, &upload.check) {
            self.uploaded.created.push(name.clone());
            self.pending_trust.push(name.clone());
        }
        let note = match note {
            None if creating => Some(CREATED.to_owned()),
            note => note,
        };
        Ok(Row::new(
            upload.name.as_str(),
            upload.version.as_str(),
            entry.label.as_str(),
            note,
        ))
    }

    /// Package once and upload directly via `crates-io` + `reqwest` for stock
    /// crates.io uploads with a registry token, or fall back to subprocess
    /// execution for custom publishers and tokenless local runs.
    fn upload_one(
        &mut self,
        entry: &Entry,
        upload: &Upload,
        coord: &str,
        upload_env: &UploadEnv<'_>,
        slot: CrateSlot,
    ) -> Result<Option<String>, UploadFailure> {
        if let Some(npm) = &upload.npm {
            self.upload_npm_direct(entry, upload, npm, coord, upload_env, slot)
        } else if let Some(token) = direct_upload_token(upload, upload_env.token) {
            let packaged = package_for_crates_io(upload).map_err(|error| {
                self.flush_created();
                stopped(entry, upload, error)
            })?;
            self.retry_upload(entry, upload, slot, |runner, _attempt| {
                runner.upload_direct(upload, coord, token, &packaged, &registry::LISTING_DELAYS)
            })
        } else {
            self.retry_upload(entry, upload, slot, |runner, attempt| {
                let listing = if attempt == 0 {
                    ListingCheck::AlreadyChecked
                } else {
                    ListingCheck::CheckFirst
                };
                publish_checked_with_listing(
                    upload,
                    upload_env,
                    runner.crates_io.index,
                    &registry::LISTING_DELAYS,
                    listing,
                )
            })
        }
    }

    /// Run `attempt` under the shared burst / rate-limit retry loop, flushing
    /// any pending trust rows on stop.
    fn retry_upload<F>(
        &mut self,
        entry: &Entry,
        upload: &Upload,
        slot: CrateSlot,
        mut attempt: F,
    ) -> Result<Option<String>, UploadFailure>
    where
        F: FnMut(&mut Self, u8) -> Result<Option<String>>,
    {
        let mut attempts: u8 = 0;
        loop {
            match attempt(self, attempts) {
                Ok(note) => return Ok(note),
                Err(error) => {
                    match self
                        .burst
                        .handle_failure(&error, slot, &mut self.pending_trust, attempts)
                    {
                        UploadStep::Retry(delay) => {
                            attempts = attempts.saturating_add(1);
                            if !delay.is_zero() {
                                thread::sleep(delay);
                            }
                        }
                        UploadStep::Stop => return Err(stopped(entry, upload, error)),
                    }
                }
            }
        }
    }

    /// Perform one direct HTTP `PUT <api>/crates/new` upload for an already
    /// packaged `.crate` archive and wait for sparse-index visibility.
    fn upload_direct(
        &mut self,
        upload: &Upload,
        coord: &str,
        token: &str,
        packaged: &PackagedCrate,
        delays: &[Duration],
    ) -> Result<Option<String>> {
        match crates_io_publish(
            self.crates_io.api,
            token,
            &packaged.metadata,
            &packaged.tarball,
        )? {
            PublishOutcome::Published { warnings: returned } => {
                for line in returned.messages(coord) {
                    let _ = writeln!(io::stderr(), "verctl: {line}");
                    self.uploaded.warnings.push(line);
                }
                registry::wait_listed(
                    &upload.check,
                    self.crates_io.index,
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
                    self.crates_io.index,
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

    /// Pack once with the resolved JS package manager (`bun`, `pnpm`, `npm`, or
    /// `yarn`), validate the packed tarball, resolve OIDC or token auth, attach
    /// keyless Sigstore v0.3 provenance when eligible, upload directly via
    /// `PUT <registry>/<escaped-name>`, and wait for packument + tarball
    /// readiness.
    pub(super) fn upload_npm_direct(
        &mut self,
        entry: &Entry,
        upload: &Upload,
        npm: &NpmUpload,
        coord: &str,
        upload_env: &UploadEnv<'_>,
        slot: CrateSlot,
    ) -> Result<Option<String>, UploadFailure> {
        if is_public_npm_registry(&npm.registry) && npm.auth != NpmAuth::Token {
            refuse_ci_static_npm_token(upload_env.registry_token).map_err(|error| {
                self.flush_created();
                stopped(entry, upload, error)
            })?;
        }
        let resolved =
            resolve_npm_token(npm, &upload.name, upload_env.token, upload_env.github_token)
                .map_err(|error| {
                    self.flush_created();
                    stopped(entry, upload, error)
                })?;
        let mut packed = pack_publish_document_with()
            .packer(npm.packer)
            .manifest_path(&upload.manifest)
            .expected_name(&upload.name)
            .expected_version(&upload.version)
            .access(npm.access.as_str())
            .registry(&npm.registry)
            .dist_tag(&npm.dist_tag)
            .call()
            .map_err(|error| {
                self.flush_created();
                stopped(entry, upload, error)
            })?;
        if let Err(error) = maybe_attach_npm_provenance(npm, &resolved, &mut packed) {
            self.flush_created();
            return Err(stopped(entry, upload, error));
        }
        let token = resolved.token;
        self.retry_upload(entry, upload, slot, |runner, _attempt| {
            upload_packed_npm(
                upload,
                &npm.registry,
                &token,
                &packed,
                coord,
                runner.crates_io.index,
                &registry::LISTING_DELAYS,
            )
        })
    }
}

pub(super) fn upload_packed_npm(
    upload: &Upload,
    registry_url: &str,
    token: &str,
    packed: &PackedNpmPackage,
    coord: &str,
    crates_index: &str,
    delays: &[Duration],
) -> Result<Option<String>> {
    match npm_publish(registry_url, token, packed, None)? {
        NpmPublishOutcome::Published => {
            registry::wait_listed(
                &upload.check,
                crates_index,
                coord,
                &upload.version,
                &[("NPM_TOKEN", token)],
                delays,
            )?;
            Ok(None)
        }
        NpmPublishOutcome::AlreadyPublished => {
            registry::wait_listed(
                &upload.check,
                crates_index,
                coord,
                &upload.version,
                &[("NPM_TOKEN", token)],
                delays,
            )?;
            Ok(Some("already".to_owned()))
        }
        NpmPublishOutcome::RateLimited {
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
        NpmPublishOutcome::OtpRequired(_) => bail!(
            "npm publish {coord} to {registry_url} requires interactive 2FA OTP; run `verctl release bootstrap` locally for initial publish or configure npm OIDC trusted publishing with `verctl release trust`"
        ),
    }
}

/// Packaged `.crate` archive and its parsed crates.io `NewCrate` metadata.
struct PackagedCrate {
    metadata: PackageMetadata,
    tarball: PathBuf,
}

/// Token to use for direct HTTP upload when `upload` is a stock Cargo upload
/// targeting crates.io with an environment token.
fn direct_upload_token<'a>(upload: &Upload, env: Option<(&str, &'a str)>) -> Option<&'a str> {
    env.filter(|_| {
        matches!(&upload.check, Check::CratesIo { name: _ })
            && upload.argv.first().map(String::as_str) == Some("cargo")
            && upload.argv.get(1).map(String::as_str) == Some("publish")
    })
    .map(|(_, token)| token)
}

/// Package `upload` once with `cargo package` and read its normalized
/// `NewCrate` metadata from the produced `.crate` archive.
fn package_for_crates_io(upload: &Upload) -> Result<PackagedCrate> {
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
    Ok(PackagedCrate { metadata, tarball })
}

/// Resolve Cargo's target directory for `manifest`, honoring
/// `CARGO_TARGET_DIR`.
fn cargo_target_dir(manifest: &Path) -> Result<PathBuf> {
    if let Some(dir) = env::var_os("CARGO_TARGET_DIR")
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }
    Ok(members::workspace_metadata(manifest)?.target_directory)
}

/// The note on a crate a `--new` run created.
const CREATED: &str = "created with the registry token";

/// Whether `upload` creates its crate: `new_crates` allows the crate, it goes
/// to crates.io, and crates.io has none of that name.
fn creates(upload: &Upload, new_crates: &NewCrates, api: &str) -> Result<bool> {
    match &upload.check {
        Check::CratesIo { name } if new_crates.allows(name) => {
            Ok(registry::crates_io_user_owners(api, name)?.is_none())
        }
        Check::CratesIo { name: _ }
        | Check::Npm {
            registry: _,
            name: _,
        }
        | Check::Query { argv: _, dir: _ }
        | Check::Unchecked => Ok(false),
    }
}

/// The stop of a failed `upload` of `entry`, and the error that failed it.
fn stopped(entry: &Entry, upload: &Upload, error: anyhow::Error) -> UploadFailure {
    let stop = error.downcast_ref::<RateLimited>().map_or_else(
        || {
            let message = format!("{error:#}");
            let cause = message.lines().next().unwrap_or_default();
            Stop::new(&upload.name, &upload.version, cause, None)
        },
        |limited| {
            Stop::new(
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
pub(super) fn record_stop(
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
pub(super) enum ListingCheck {
    /// Query the registry before publishing.
    CheckFirst,
    /// Skip the leading query because the caller already confirmed unlisted.
    AlreadyChecked,
}

/// A locked workspace member that depends on another published member of the
/// same workspace passes `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` on
/// its first and only run (see [`allows_sibling_cooldown`]).
#[cfg_attr(not(test), expect(dead_code, reason = "called by unit tests"))]
pub(super) fn publish_checked(
    upload: &Upload,
    env: Option<(&str, &str)>,
    index: &str,
    delays: &[Duration],
) -> Result<Option<String>> {
    let upload_env = UploadEnv {
        token: env,
        registry_token: None,
        github_token: None,
        extra: &[],
        dir: None,
    };
    publish_checked_with_listing(upload, &upload_env, index, delays, ListingCheck::CheckFirst)
}

pub(super) fn publish_checked_with_listing(
    upload: &Upload,
    upload_env: &UploadEnv<'_>,
    index: &str,
    delays: &[Duration],
    listing: ListingCheck,
) -> Result<Option<String>> {
    let already = || Some("already".to_owned());
    let check = &upload.check;
    let coord = format!("{}@{}", upload.name, upload.version);
    let token = check.bearer_token(
        upload_env.token.map(|(_, val)| val),
        upload_env.github_token,
    );
    let mut query_env: Vec<(&str, &str)> = upload_env.token.into_iter().collect();
    query_env.extend_from_slice(upload_env.extra);
    if listing == ListingCheck::CheckFirst
        && !matches!(check, Check::Unchecked)
        && check
            .lists_with_token(index, &upload.version, &query_env, token)
            .with_context(|| coord.clone())?
    {
        return Ok(already());
    }
    let mut publish_env = query_env.clone();
    if allows_sibling_cooldown(upload) {
        publish_env.push(COOLDOWN_OFF);
    }
    let wait = || {
        if matches!(check, Check::Unchecked) {
            return Ok(());
        }
        registry::wait_listed_with_token(
            check,
            index,
            &coord,
            &upload.version,
            &query_env,
            token,
            delays,
        )
    };
    match process::run_inherit_in_env(&upload.argv, upload_env.dir, &publish_env, PUBLISH_TIMEOUT) {
        Ok(()) => {
            wait()?;
            Ok(None)
        }
        Err(error) => {
            let message = format!("{error:#}");
            if already_published(&message) {
                wait().with_context(|| message.clone())?;
                Ok(already())
            } else if let Some(limit) = rate_limited(&message) {
                Err(RateLimited { coord, limit }.into())
            } else {
                Err(error).context(coord)
            }
        }
    }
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
