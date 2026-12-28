use std::path::PathBuf;

use clap::{Args, ValueEnum, ValueHint};
use ctl_core::DryRunArgs;
use verctl_core::config::Prerelease;
use verctl_release::{
    Writes,
    init::{
        BuiltinTarget, ConfigFormat, ConflictPolicy, FileSelection, InitOptions, PackslipMode,
        RepoInspection,
    },
};

/// Configuration file format accepted by `--config-format`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum InitConfigFormat {
    /// `.config/ver.toml`
    Toml,
    /// `.config/ver.yaml`
    Yaml,
    /// `.config/ver.jsonc`
    Jsonc,
}

impl From<InitConfigFormat> for ConfigFormat {
    fn from(value: InitConfigFormat) -> Self {
        match value {
            InitConfigFormat::Toml => Self::Toml,
            InitConfigFormat::Yaml => Self::Yaml,
            InitConfigFormat::Jsonc => Self::Jsonc,
        }
    }
}

/// Built-in binary release target accepted by `--targets`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum InitTarget {
    /// `darwin-arm64`
    #[value(name = "darwin-arm64")]
    DarwinArm64,
    /// `linux-x64`
    #[value(name = "linux-x64")]
    LinuxX64,
    /// `linux-arm64`
    #[value(name = "linux-arm64")]
    LinuxArm64,
    /// `linux-x64-musl`
    #[value(name = "linux-x64-musl")]
    LinuxX64Musl,
    /// `linux-arm64-musl`
    #[value(name = "linux-arm64-musl")]
    LinuxArm64Musl,
}

impl From<InitTarget> for BuiltinTarget {
    fn from(value: InitTarget) -> Self {
        match value {
            InitTarget::DarwinArm64 => Self::DarwinArm64,
            InitTarget::LinuxX64 => Self::LinuxX64,
            InitTarget::LinuxArm64 => Self::LinuxArm64,
            InitTarget::LinuxX64Musl => Self::LinuxX64Musl,
            InitTarget::LinuxArm64Musl => Self::LinuxArm64Musl,
        }
    }
}

/// Arguments of `ver init`.
#[derive(Debug, Args)]
#[non_exhaustive]
#[expect(
    clippy::struct_excessive_bools,
    reason = "paired CLI toggle flags (--yes/--force/--no-assets and --<file>/--no-<file>) map directly to clap options"
)]
pub struct InitArgs {
    /// Directory inside the repository to initialize. Defaults to the current
    /// working directory (resolved to the covering Git repository root).
    #[arg(long, value_hint = ValueHint::DirPath)]
    pub path: Option<PathBuf>,
    /// Accept detected repository defaults without prompting.
    #[arg(short = 'y', long)]
    pub yes: bool,
    /// Overwrite existing differing `.config/ver.*`,
    /// `.github/workflows/release.yml`, or `.config/packslip.toml` files
    /// instead of skipping them.
    #[arg(long)]
    pub force: bool,
    /// The shared `--dry-run` flag (`-n` / `--dry-run`).
    #[command(flatten)]
    pub dry: DryRunArgs,
    /// Format for the generated `.config/ver.*` file.
    #[arg(long, value_enum)]
    pub config_format: Option<InitConfigFormat>,
    /// Override the publisher for detected packages (`cargo`, `bun`, `npm`,
    /// `none`).
    #[arg(long, value_name = "NAME")]
    pub publisher: Option<String>,
    /// Override the registry URL for detected packages.
    #[arg(long, value_name = "URL")]
    pub registry: Option<String>,
    /// GitHub or crates.io owner logins declared on crates.io packages
    /// (comma-separated or repeatable).
    #[arg(long = "owners", value_name = "LOGIN", value_delimiter = ',')]
    pub owners: Vec<String>,
    /// Configure a prerelease channel on detected packages (lowercase ASCII
    /// letters, such as `rc`).
    #[arg(long, value_name = "TAG", value_parser = parse_prerelease_tag)]
    pub prerelease: Option<Prerelease>,
    /// Built-in binary release targets to configure under `[assets]`
    /// (comma-separated or repeatable).
    #[arg(long, value_enum, value_delimiter = ',', overrides_with = "no_assets")]
    pub targets: Vec<InitTarget>,
    /// Disable binary release assets even when binary targets are detected.
    #[arg(long, overrides_with = "targets")]
    pub no_assets: bool,
    /// Generate `.config/packslip.toml` and wire `[packslip]` signing.
    #[arg(long, overrides_with = "no_packslip")]
    pub packslip: bool,
    /// Skip `.config/packslip.toml` and `[packslip]`.
    #[arg(long, overrides_with = "packslip")]
    pub no_packslip: bool,
    /// Update or create `mise.toml` with the `verctl` tool pin.
    #[arg(long, overrides_with = "no_mise")]
    pub mise: bool,
    /// Leave `mise.toml` untouched.
    #[arg(long, overrides_with = "mise")]
    pub no_mise: bool,
    /// Create `.github/workflows/release.yml`.
    #[arg(long, overrides_with = "no_workflow")]
    pub workflow: bool,
    /// Skip `.github/workflows/release.yml`.
    #[arg(long, overrides_with = "workflow")]
    pub no_workflow: bool,
    /// Create `.changeset/README.md`.
    #[arg(long, overrides_with = "no_changeset")]
    pub changeset: bool,
    /// Skip `.changeset/README.md`.
    #[arg(long, overrides_with = "changeset")]
    pub no_changeset: bool,
    /// Git ref or 40-character commit SHA used for the reusable `release.yml`
    /// workflow reference.
    #[arg(long, value_name = "REF")]
    pub workflow_ref: Option<String>,
}

fn parse_prerelease_tag(raw: &str) -> Result<Prerelease, String> {
    Prerelease::new(raw).map_err(|error| format!("{error:#}"))
}

impl InitArgs {
    /// Whether `--dry-run` was given.
    #[must_use]
    pub const fn dry_run(&self) -> bool {
        self.dry.dry_run
    }

    /// Whether `init` applies writes or only previews them.
    #[must_use]
    pub const fn writes(&self) -> Writes {
        if self.dry_run() { Writes::DryRun } else { Writes::Apply }
    }

    /// Returns `true` when `--yes` or any explicit configuration flag was
    /// supplied, selecting non-interactive reconciliation with defaults for
    /// omitted options.
    #[must_use]
    pub const fn is_non_interactive(&self) -> bool {
        self.yes
            || self.force
            || self.config_format.is_some()
            || self.publisher.is_some()
            || self.registry.is_some()
            || !self.owners.is_empty()
            || self.prerelease.is_some()
            || !self.targets.is_empty()
            || self.no_assets
            || self.packslip
            || self.no_packslip
            || self.mise
            || self.no_mise
            || self.workflow
            || self.no_workflow
            || self.changeset
            || self.no_changeset
            || self.workflow_ref.is_some()
    }

    /// Build [`InitOptions`] by applying explicit CLI overrides on top of
    /// `inspection.recommended_options(...)`.
    #[must_use]
    pub fn to_options(
        &self,
        inspection: &RepoInspection,
        verctl_version: &str,
        release_sha: Option<&str>,
    ) -> InitOptions {
        let mut options = inspection.recommended_options(verctl_version, release_sha);
        if let Some(format) = self.config_format {
            options.config_format = format.into();
        }
        if let Some(publisher) = &self.publisher {
            options.publisher_override = Some(publisher.clone());
        }
        if let Some(registry) = &self.registry {
            options.registry_override = Some(registry.clone());
        }
        if !self.owners.is_empty() {
            options.owners.clone_from(&self.owners);
        }
        if let Some(prerelease) = &self.prerelease {
            options.prerelease = Some(prerelease.clone());
        }
        if self.no_assets {
            options.targets.clear();
            options.asset_bin = None;
            options.packslip = PackslipMode::Disabled;
        } else if !self.targets.is_empty() {
            options.targets = self
                .targets
                .iter()
                .copied()
                .map(BuiltinTarget::from)
                .collect();
        }
        if self.packslip {
            options.packslip = PackslipMode::Enabled;
        } else if self.no_packslip {
            options.packslip = PackslipMode::Disabled;
        }
        if self.mise {
            options.mise = FileSelection::Include;
        } else if self.no_mise {
            options.mise = FileSelection::Exclude;
        }
        if self.workflow {
            options.workflow = FileSelection::Include;
        } else if self.no_workflow {
            options.workflow = FileSelection::Exclude;
        }
        if self.changeset {
            options.changeset = FileSelection::Include;
        } else if self.no_changeset {
            options.changeset = FileSelection::Exclude;
        }
        if let Some(workflow_ref) = &self.workflow_ref {
            options.workflow_ref = Some(workflow_ref.clone());
        }
        if self.force {
            options.conflict_policy = ConflictPolicy::Overwrite;
        }
        options
    }
}
