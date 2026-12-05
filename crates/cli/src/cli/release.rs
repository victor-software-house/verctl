use std::ffi::OsString;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use clap::parser::ValueSource;
use clap::{Args, CommandFactory, Subcommand};
use ctl_core::{DryRunArgs, flags, parser};
use verctl_core::config::Attest;
use verctl_release::Writes;
use verctl_release::first_publish::TrustpubPolicy;

use super::Cli;

/// Arguments of `release`: the options of a release, and the step after it.
///
/// It derefs to its [`ReleaseOptions`], so `args.config` reads one of them.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct ReleaseArgs {
    /// The options of a release, which `release bootstrap` takes too.
    #[command(flatten)]
    pub options: ReleaseOptions,
    /// `release asset <target>`, `release packslip`, `release bootstrap`, or
    /// `release trust`. Without one, `release` publishes.
    #[command(subcommand)]
    pub step: Option<ReleaseStep>,
}

impl Deref for ReleaseArgs {
    type Target = ReleaseOptions;

    fn deref(&self) -> &ReleaseOptions {
        &self.options
    }
}

/// The options of a release, which `release` and `release bootstrap` both
/// take.
#[derive(Debug, Clone, Args)]
#[non_exhaustive]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap Args maps each independent boolean CLI flag to a bool field"
)]
pub struct ReleaseOptions {
    /// Package map. Discovers .config/ver.{toml,yaml,yml,jsonc,json} when
    /// omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// The shared `--dry-run` flag.
    #[command(flatten)]
    pub dry: DryRunArgs,
    /// Leave declared assets out of the completeness check, for a workflow
    /// that builds none.
    #[arg(short = 's', long)]
    pub skip_assets: bool,
    /// The file names of the assets the release workflow's plan expects at
    /// this version commit, comma separated. `release` then declares exactly
    /// these, so a leg declares what the plan scheduled. Without it,
    /// `release` declares the targets this commit's own config names.
    #[arg(long, value_delimiter = ',')]
    pub declared_assets: Vec<String>,
    /// Create and publish tags and Releases only. `release` runs no publisher,
    /// and refuses a package whose version the registry does not list, so a
    /// job that has no registry credential cannot upload.
    #[arg(short = 'r', long)]
    pub releases_only: bool,
    /// The directory containing the tarballs `release asset` built. `release`
    /// uploads each declared one its draft, or its mutable published Release,
    /// lacks before any registry upload, and fails before it writes anything
    /// when one is missing. Without it, the Release must already contain every
    /// declared asset.
    #[arg(short = 'a', long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    pub assets_dir: Option<PathBuf>,
    /// The proofs `release` may go past.
    #[command(flatten)]
    pub allow: AllowArgs,
    /// Create each crate crates.io lacks with `VERCTL_REGISTRY_TOKEN`, which
    /// is then required. Trusted publishing, `VERCTL_TRUSTED_PUBLISHING_TOKEN`,
    /// still publishes every other crate, and both may be set.
    #[arg(short = 'N', long = "new")]
    pub new_crates: bool,
    /// When the only release-proof failures are crates missing from crates.io,
    /// stage declared assets onto the mutable draft Release at HEAD without
    /// publishing crates or creating a tag, and exit zero with
    /// `awaiting-bootstrap`.
    #[arg(long)]
    pub stage_missing: bool,
    /// Write `staged=true` or `staged=false` for `$GITHUB_OUTPUT` when set.
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::FilePath)]
    pub github_output: Option<PathBuf>,
    /// Allow a static `VERCTL_REGISTRY_TOKEN` in CI for non-crates.io
    /// registries that do not support OIDC trusted publishing. crates.io
    /// uploads in CI still require OIDC trusted publishing even when this flag
    /// is set.
    #[arg(long)]
    pub allow_static_registry_token: bool,
    /// The variable each publisher reads the registry token from, such as
    /// `CARGO_REGISTRY_TOKEN` for crates.io or `CARGO_REGISTRIES_<NAME>_TOKEN`
    /// for another cargo registry. The token itself comes from
    /// `VERCTL_REGISTRY_TOKEN` or `VERCTL_TRUSTED_PUBLISHING_TOKEN`, and no
    /// flag takes it, so it never reaches an argv. Only the publisher and its
    /// registry `query` run with it.
    #[arg(long, default_value = "CARGO_REGISTRY_TOKEN", value_parser = variable_name)]
    pub registry_token_env: String,
    /// The crates.io API root that `release` reads owners and trusted
    /// publishers from. Point it at crates.io's staging instance,
    /// `https://staging.crates.io/api/v1`, to prove a staging release.
    #[arg(long, value_name = "URL", default_value = verctl_registry::CRATES_IO_API)]
    pub crates_io_api: String,
    /// The crates.io sparse index root that `release` reads to learn whether a
    /// crate version is already published. Point it at crates.io's staging
    /// index, `https://index.staging.crates.io`, for a staging release.
    #[arg(long, value_name = "URL", default_value = verctl_registry::CRATES_IO_INDEX)]
    pub crates_io_index: String,
}

/// A valued option of `release` that has a default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DefaultedOption {
    /// `--registry-token-env`.
    RegistryTokenEnv,
    /// `--crates-io-api`.
    CratesIoApi,
    /// `--crates-io-index`.
    CratesIoIndex,
}

impl DefaultedOption {
    /// Each valued option with its argument id.
    const ALL: [(Self, &'static str); 3] = [
        (Self::RegistryTokenEnv, "registry_token_env"),
        (Self::CratesIoApi, "crates_io_api"),
        (Self::CratesIoIndex, "crates_io_index"),
    ];
}

/// Which valued options of `release bootstrap` were set after the verb, by
/// flag or by environment variable, and not left to their default.
///
/// clap fills a default into the options after the verb, so the value alone
/// cannot say whether `release --crates-io-api <staging> bootstrap` named
/// the staging API. Its [`ValueSource`] can.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubcommandOverrides(Vec<DefaultedOption>);

impl SubcommandOverrides {
    /// Which options `raw`, the command line, sets after `release bootstrap`.
    /// None are when the command line is not a `release bootstrap`.
    ///
    /// It parses as ctl-core's `App` does: the same command with
    /// [`parser::apply_defaults`], so a repeated flag parses as it does there,
    /// then [`flags::env_under_flags`], on the argv `App` reads. `App` rewrites
    /// no argv before that, and `mounted_as` only answers `--usage-spec`, so
    /// both parses see the same words and the same value sources.
    ///
    /// # Errors
    ///
    /// Returns clap's error when `raw` does not parse, which a command line
    /// that already parsed never does.
    pub fn read(raw: &[OsString]) -> Result<Self, clap::Error> {
        let command = flags::env_under_flags(parser::apply_defaults(Cli::command()), raw)?;
        let matches = command.try_get_matches_from(raw)?;
        let Some(bootstrap) = matches
            .subcommand_matches("release")
            .and_then(|release| release.subcommand_matches("bootstrap"))
        else {
            return Ok(Self::default());
        };
        Ok(Self(
            DefaultedOption::ALL
                .into_iter()
                .filter(|(_, id)| {
                    matches!(
                        bootstrap.value_source(id),
                        Some(ValueSource::CommandLine | ValueSource::EnvVariable)
                    )
                })
                .map(|(valued, _)| valued)
                .collect(),
        ))
    }

    /// Whether the option was set after the verb.
    #[must_use]
    pub fn has(&self, valued: DefaultedOption) -> bool {
        self.0.contains(&valued)
    }
}

impl ReleaseOptions {
    /// These options with the ones written before the verb, as `release
    /// --dry-run bootstrap` writes them: a switch counts when either sets it,
    /// and a list or a directory when this contains none. Each valued option
    /// keeps the value after the verb only when `after` shows it was set
    /// there, and takes the value before the verb otherwise.
    #[must_use]
    pub fn under(mut self, before: &Self, after: &SubcommandOverrides) -> Self {
        if self.config.is_none() {
            self.config.clone_from(&before.config);
        }
        if !after.has(DefaultedOption::RegistryTokenEnv) {
            self.registry_token_env
                .clone_from(&before.registry_token_env);
        }
        if !after.has(DefaultedOption::CratesIoApi) {
            self.crates_io_api.clone_from(&before.crates_io_api);
        }
        if !after.has(DefaultedOption::CratesIoIndex) {
            self.crates_io_index.clone_from(&before.crates_io_index);
        }
        self.dry.dry_run |= before.dry.dry_run;
        self.skip_assets |= before.skip_assets;
        self.releases_only |= before.releases_only;
        self.new_crates |= before.new_crates;
        self.stage_missing |= before.stage_missing;
        self.allow_static_registry_token |= before.allow_static_registry_token;
        self.allow.allow_workflow_change |= before.allow.allow_workflow_change;
        self.allow.allow_off_default_branch |= before.allow.allow_off_default_branch;
        if self.declared_assets.is_empty() {
            self.declared_assets.clone_from(&before.declared_assets);
        }
        if self.assets_dir.is_none() {
            self.assets_dir.clone_from(&before.assets_dir);
        }
        if self.github_output.is_none() {
            self.github_output.clone_from(&before.github_output);
        }
        self
    }
}

/// The value parser of `--registry-token-env`: a variable name as POSIX
/// defines one, letters, digits, and underscores that do not start with a
/// digit ([POSIX Name]). A name outside that set could not be exported by a
/// shell, and a publisher run from one would never see the token.
///
/// [POSIX Name]: https://pubs.opengroup.org/onlinepubs/9799919799/basedefs/V1_chap03.html#tag_03_216
fn variable_name(value: &str) -> Result<String, String> {
    let mut chars = value.chars();
    let starts = chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic());
    if starts && chars.all(|rest| rest == '_' || rest.is_ascii_alphanumeric()) {
        Ok(value.to_owned())
    } else {
        Err(format!(
            "{value:?} is not a variable name: use letters, digits, and underscores, and start with a letter or an underscore"
        ))
    }
}

/// The steps under `release`.
///
/// Not `#[non_exhaustive]`: the binary is its own crate and matches the steps
/// exhaustively, as it does the command list.
/// A new step then fails its build until it is run.
#[derive(Debug, Subcommand)]
pub enum ReleaseStep {
    /// Build one native tarball that `assets` declares for the GitHub Release.
    /// `release --assets-dir` uploads it. A vendored set's archive is built
    /// and uploaded here, unless `--dry-run`.
    Asset(AssetArgs),
    /// Sign the packslip of the Release the config declares: keyless with the
    /// job's identity, or with the key in `VERCTL_PACKSLIP_KEY` and no
    /// transparency-log entry. It downloads the declared tarballs the draft
    /// has and `--assets-dir` lacks, and writes the release.toml with each
    /// target's `packslip` table. It needs `packslip` on `PATH`; the served
    /// `ver` task installs it.
    Packslip(PackslipArgs),
    /// `release --new` for the crates named, or every crate crates.io lacks,
    /// then `release trust` for each crate that run created (also enabling
    /// crates.io `trustpub_only` unless opted out). It takes every option
    /// `release` takes, and needs `VERCTL_REGISTRY_TOKEN` and
    /// `VERCTL_OWNER_TOKEN`. `--dry-run` needs neither.
    Bootstrap(BootstrapArgs),
    /// Add this repository's trusted publisher entry to each crate that has
    /// none, require trusted-publishing-only uploads (`trustpub_only`) unless
    /// opted out, and leave every other entry alone. `--dry-run` lists what
    /// it would change.
    Trust(TrustArgs),
}

/// The proofs `release` may go past, each an independent switch with its own
/// variable.
#[derive(Debug, Clone, Args)]
#[non_exhaustive]
pub struct AllowArgs {
    /// Release even when `.github/workflows/` at HEAD differs from the
    /// default branch's tip. The report lists it under `allowed`.
    #[arg(short = 'W', long)]
    pub allow_workflow_change: bool,
    /// Release from a commit the default branch does not contain. The report
    /// lists it under `allowed`.
    #[arg(short = 'B', long)]
    pub allow_off_default_branch: bool,
}

/// Arguments of `release asset`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct AssetArgs {
    /// The target id to build (`darwin-arm64`, `linux-x64`). A workflow sets
    /// `VERCTL_TARGET` and runs the bare verb.
    #[arg(env = "VERCTL_TARGET")]
    pub target: String,
    /// Package map. Defaults to the one named before `asset`, or discovers
    /// .config/ver.{toml,yaml,yml,jsonc,json} when omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// The shared `--dry-run` flag: build and upload nothing for a vendored
    /// set. A package tarball is built either way and never uploaded here.
    #[command(flatten)]
    pub dry: DryRunArgs,
    /// Build and upload this set under `vendored` instead of `assets`. With
    /// it, the upload creates the set's Release when it is missing and adds a
    /// `.sha256` beside the archive.
    #[arg(short = 'v', long)]
    pub vendored: Option<String>,
    /// Pack this running verctl as the binary, with neither `prepare` nor
    /// `build`, when the target's triple is the one this verctl was compiled
    /// for. A target of another triple compiles with its own `prepare` and
    /// `build`, so a glibc build never ships as a musl tarball. A target that
    /// packs `files` refuses it, and so does a release of another version than
    /// this verctl's. verctl's own release workflow sets
    /// `VERCTL_PREBUILT_SELF` to `true` or `false`.
    #[arg(long, conflicts_with = "vendored")]
    pub prebuilt_self: bool,
}

/// Arguments of `release packslip`: the values the release workflow's plan
/// writes. Each reads its `VERCTL_*` variable, so the workflow sets `env:`
/// and runs the bare verb. The key has no flag. It comes from
/// `VERCTL_PACKSLIP_KEY` alone and never reaches an argv.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct PackslipArgs {
    /// The packslip manifest, a release.toml: the plan's `packslip` output.
    /// When omitted, the config's `packslip.manifest` counts, and without
    /// that the packslip lists `assets.bin` and no resource.
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::FilePath)]
    pub manifest: Option<PathBuf>,
    /// The release tag, such as `v1.2.0`: the plan's `tag` output.
    #[arg(long)]
    pub tag: String,
    /// The version the packslip records, such as `1.2.0`: the plan's
    /// `version` output.
    #[arg(long, value_name = "VERSION")]
    pub release_version: String,
    /// The commit the release is made at: the plan's `commit` output.
    #[arg(long, value_name = "SHA")]
    pub commit: String,
    /// How the tarballs are attested, `true`, `link`, or `false`: the plan's
    /// `packslip-attest` output. When omitted, the config's `packslip.attest`
    /// counts. `false` links no attestation.
    #[arg(long, value_name = "MODE")]
    pub attest: Option<Attest>,
    /// The directory containing this run's tarballs, where the downloaded
    /// tarballs and the bundle `packslip.sigstore.json` are written.
    #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    pub assets_dir: PathBuf,
}

/// Arguments of `release bootstrap`: a release with `--new`, then `release
/// trust`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct BootstrapArgs {
    /// The crates the release may create, as the crate names of the
    /// manifests. With none, every crate crates.io lacks. Another crate
    /// crates.io lacks fails the release proof.
    #[arg(value_name = "CRATE")]
    pub crates: Vec<String>,
    /// Keep API-token publishing enabled on crates.io for this run instead of
    /// enforcing `trustpub_only = true` after adding the trusted publisher
    /// entry. `check registry` and `check trust` read `trusted_publishing_only`
    /// from the declarations file, so pair this with
    /// `trusted_publishing_only = false` to keep token publishing allowed
    /// permanently.
    #[arg(short = 'T', long)]
    pub allow_token_publish: bool,
    /// The options of a release.
    #[command(flatten)]
    pub options: ReleaseOptions,
}

/// Arguments of `release trust`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct TrustArgs {
    /// The crates to handle, as the crate names of the manifests. With none,
    /// every crate the repository uploads to crates.io.
    #[arg(value_name = "CRATE")]
    pub crates: Vec<String>,
    /// Package map. Defaults to the one named before `trust`, or discovers
    /// .config/ver.{toml,yaml,yml,jsonc,json} when omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// The shared `--dry-run` flag: list what would change, and send no
    /// `POST` or `PATCH`.
    #[command(flatten)]
    pub dry: DryRunArgs,
    /// Keep API-token publishing enabled on crates.io for this run instead of
    /// enforcing `trustpub_only = true`. `check registry` and `check trust`
    /// read `trusted_publishing_only` from the declarations file, so pair this
    /// with `trusted_publishing_only = false` to keep token publishing allowed
    /// permanently.
    #[arg(short = 'T', long)]
    pub allow_token_publish: bool,
    /// The crates.io API root that `trust` reads entries from and adds them
    /// to. Point it at crates.io's staging instance,
    /// `https://staging.crates.io/api/v1`, to prove a staging run.
    #[arg(long, value_name = "URL", default_value = verctl_registry::CRATES_IO_API)]
    pub crates_io_api: String,
}

impl BootstrapArgs {
    /// Whether `release bootstrap` should enforce crates.io `trustpub_only`
    /// on created crates.
    #[must_use]
    pub const fn trustpub_policy(&self) -> TrustpubPolicy {
        if self.allow_token_publish {
            TrustpubPolicy::Skip
        } else {
            TrustpubPolicy::Enforce
        }
    }
}

impl TrustArgs {
    /// Whether `--dry-run` was given before or after `trust`, so a flag
    /// written at the `release` level can never turn a dry run into a write.
    #[must_use]
    pub fn dry_run_under(&self, release: &ReleaseArgs) -> bool {
        self.dry.dry_run || release.dry_run()
    }

    /// Whether `release trust` applies writes or only previews them.
    #[must_use]
    pub fn writes_under(&self, release: &ReleaseArgs) -> Writes {
        if self.dry_run_under(release) { Writes::DryRun } else { Writes::Apply }
    }

    /// Whether `release trust` should enforce crates.io `trustpub_only`.
    #[must_use]
    pub const fn trustpub_policy(&self) -> TrustpubPolicy {
        if self.allow_token_publish {
            TrustpubPolicy::Skip
        } else {
            TrustpubPolicy::Enforce
        }
    }

    /// The config named after `trust`, or else the one named before it.
    #[must_use]
    pub fn config_under<'a>(&'a self, release: &'a ReleaseArgs) -> Option<&'a Path> {
        resolve_config(self.config.as_deref(), release)
    }
}

fn resolve_config<'a>(local: Option<&'a Path>, release: &'a ReleaseArgs) -> Option<&'a Path> {
    local.or(release.config.as_deref())
}

impl ReleaseOptions {
    /// Whether `--dry-run` was given.
    #[must_use]
    pub fn dry_run(&self) -> bool {
        self.dry.dry_run
    }

    /// Whether this release applies writes or only previews them.
    #[must_use]
    pub fn writes(&self) -> Writes {
        if self.dry_run() { Writes::DryRun } else { Writes::Apply }
    }
}

impl AssetArgs {
    /// Whether `--dry-run` was given.
    #[must_use]
    pub fn dry_run(&self) -> bool {
        self.dry.dry_run
    }

    /// Whether `--dry-run` was given before or after `asset`, so a flag written
    /// at the `release` level can never turn a dry run into an upload.
    #[must_use]
    pub fn dry_run_under(&self, release: &ReleaseArgs) -> bool {
        self.dry_run() || release.dry_run()
    }

    /// The config named after `asset`, or else the one named before it.
    #[must_use]
    pub fn config_under<'a>(&'a self, release: &'a ReleaseArgs) -> Option<&'a Path> {
        resolve_config(self.config.as_deref(), release)
    }
}
