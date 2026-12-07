use std::path::PathBuf;

use clap::builder::BoolishValueParser;
use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};
use ctl_core::completion::CompletionCommand;
use ctl_core::{ColorLong, DryRunArgs, EnvPrefix, FormatArgs};
use semver::Version;
use verctl_core::config::Prerelease;
use verctl_release::Writes;

mod init;
mod release;

pub use init::{InitArgs, InitConfigFormat, InitTarget};
pub use release::{
    AllowArgs, AssetArgs, BootstrapArgs, DefaultedOption, PackslipArgs, ReleaseArgs,
    ReleaseOptions, ReleaseStep, SubcommandOverrides, TrustArgs,
};

/// Stack-agnostic version PRs from Changesets-format fragments.
///
/// `env_prefix` binds every long option, at every depth, to `VERCTL_<LONG>`,
/// so an action or a CI step sets `env:` and runs the bare verb. A flag on the
/// command line wins over its variable, and an empty variable is unset.
#[derive(Debug, Parser)]
#[command(
    name = "ver",
    version,
    about = "Stack-agnostic version PRs from Changesets-format fragments",
    arg_required_else_help = true,
    env_prefix = "VERCTL"
)]
pub struct Cli {
    /// Output format selection shared by every command.
    #[command(flatten)]
    pub format: FormatArgs,
    /// Color selection shared by every command.
    #[command(flatten)]
    pub color: ColorLong,
    /// Fail before any command runs when this verctl is older than
    /// `<VERSION>`, in semver order, where a candidate such as `0.8.6-rc.14`
    /// orders below `0.8.6`. A release workflow passes it as a flag: a verctl
    /// that predates the option fails on the unknown flag, where it would
    /// ignore an unknown variable.
    #[arg(long, global = true, value_name = "VERSION")]
    pub min_version: Option<Version>,
    /// Suppress the notice emitted when tool-invoking commands run outside a
    /// `mise` environment.
    #[arg(
        long,
        global = true,
        env = "VERCTL_NO_MISE_NOTICE",
        action = ArgAction::SetTrue,
        value_parser = BoolishValueParser::new(),
    )]
    pub no_mise_notice: bool,
    /// The command to run.
    #[command(subcommand)]
    pub command: Command,
}

/// The verctl commands.
#[derive(Debug, Subcommand)]
#[expect(
    clippy::large_enum_variant,
    reason = "Command is parsed once per CLI invocation; boxing ReleaseArgs would break the public variant"
)]
pub enum Command {
    /// Print the installed-version operator contract.
    Instructions,
    /// Print the installed-version Agent Skill (`SKILL.md`).
    Skill,
    /// Inspect an existing repository and adopt `verctl` configuration,
    /// `mise.toml` pin, release workflow, and `.changeset/`.
    Init(InitArgs),
    /// List pending fragments, the asset plan, and HEAD's incomplete
    /// releases. `--github-output` writes the release workflow's plan.
    Status(StatusArgs),
    /// Run the named checks, or `fragments` and `served` when none is named.
    Check(CheckArgs),
    /// Apply fragment bumps. `--pr` opens the Version PR. `--dry-run` previews.
    Bump(BumpArgs),
    /// Release the versions on HEAD: publish with cargo or bun, and create the
    /// GitHub Release.
    /// `release asset <target>` builds one asset, `release packslip` signs the
    /// packslip, `release --new` may create the crates crates.io lacks,
    /// `release trust` registers the trusted publisher, and `release
    /// bootstrap` is `release --new` then `release trust`.
    Release(ReleaseArgs),
    /// Rewrite pins and render served templates at the versions on HEAD.
    Render(RenderArgs),
    /// Plan the validation jobs declared in `[ci]`.
    Ci(CiArgs),
    /// Check the API of each crates.io crate whose next release is a patch.
    Semver(SemverArgs),
    /// ctl-core's `completion <shell>` verb.
    #[command(flatten)]
    Completion(CompletionCommand),
}

/// Arguments of `semver`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct SemverArgs {
    /// Directory of fragments. Defaults to .changeset.
    #[arg(short = 'd', long, default_value = ".changeset", value_hint = clap::ValueHint::DirPath)]
    pub dir: PathBuf,
    /// Package map. Discovers .config/ver.{toml,yaml,yml,jsonc,json} when
    /// omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
}

/// Arguments of `ci`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct CiArgs {
    /// Package map. Discovers .config/ver.{toml,yaml,yml,jsonc,json} when
    /// omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// Write `matrix` for `$GITHUB_OUTPUT`.
    #[arg(long, value_hint = clap::ValueHint::FilePath)]
    pub github_output: Option<PathBuf>,
}

/// Arguments of `render`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct RenderArgs {
    /// Package map. Discovers .config/ver.{toml,yaml,yml,jsonc,json} when
    /// omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// The shared `--dry-run` flag.
    #[command(flatten)]
    pub dry: DryRunArgs,
}

impl RenderArgs {
    /// Whether `--dry-run` was given.
    #[must_use]
    pub fn dry_run(&self) -> bool {
        self.dry.dry_run
    }
}

/// Arguments of `status`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct StatusArgs {
    /// Directory of fragments. Defaults to .changeset.
    #[arg(short = 'd', long, default_value = ".changeset", value_hint = clap::ValueHint::DirPath)]
    pub dir: PathBuf,
    /// Package map. Discovers .config/ver.{toml,yaml,yml,jsonc,json} when
    /// omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// Plan this set under `vendored` instead of the packages' `assets`.
    #[arg(short = 'v', long)]
    pub vendored: Option<String>,
    /// Leave declared assets out of the completeness check, for a workflow
    /// that builds none.
    #[arg(short = 's', long)]
    pub skip_assets: bool,
    /// Fetch the full history and write the release workflow's plan to this
    /// file: `has_assets`, `tag`, `matrix`, `commits`, `pending`, and
    /// `assets`. Needs `GITHUB_TOKEN` or `GH_TOKEN`. With `--vendored` it
    /// writes only `has_assets`, `tag`, and `matrix`, and needs no token.
    #[arg(long, value_hint = clap::ValueHint::FilePath)]
    pub github_output: Option<PathBuf>,
    /// The crates.io sparse index root that `status` reads to learn whether a
    /// crate version is already published. Point it at crates.io's staging
    /// index, `https://index.staging.crates.io`, for a staging release.
    #[arg(long, value_name = "URL", default_value = verctl_registry::CRATES_IO_INDEX)]
    pub crates_io_index: String,
    /// Plan a standalone package at `0.0.0` that crates.io lacks, as
    /// `release --new` creates it.
    #[arg(short = 'N', long = "new")]
    pub new_crates: bool,
}

/// Arguments of `check`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct CheckArgs {
    /// Directory of fragments. Defaults to .changeset.
    #[arg(short = 'd', long, default_value = ".changeset", value_hint = clap::ValueHint::DirPath)]
    pub dir: PathBuf,
    /// Package map. Discovers .config/ver.{toml,yaml,yml,jsonc,json} when
    /// omitted. The fragments are planned against it as `bump` would.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// The checks to run. With none, `check` runs `fragments` and `served`,
    /// which need only the checkout.
    #[arg(value_name = "CHECK")]
    pub checks: Vec<Check>,
    /// Run every check. Any check named beside it runs once, with the rest.
    #[arg(short = 'a', long)]
    pub all: bool,
    /// The crates.io API root that `registry` and `trust` reads owners and
    /// trusted publishers from. Point it at crates.io's staging instance,
    /// `https://staging.crates.io/api/v1`, to prove a staging release.
    #[arg(long, value_name = "URL", default_value = verctl_registry::CRATES_IO_API)]
    pub crates_io_api: String,
    /// The crates.io sparse index root that the release gate of `registry`
    /// reads to learn whether a crate version is already published. Point it
    /// at crates.io's staging index, `https://index.staging.crates.io`, for a
    /// staging release.
    #[arg(long, value_name = "URL", default_value = verctl_registry::CRATES_IO_INDEX)]
    pub crates_io_index: String,
    /// How many seconds `registry` waits for a running release workflow run
    /// at the default branch's tip to end, before it decides the gate. Past
    /// it the check fails, naming the run and this limit. It counts only on a
    /// `pull_request`, `pull_request_target` or `merge_group` event.
    #[arg(long, value_name = "SECONDS", default_value_t = 1800)]
    pub release_wait: u64,
}

impl CheckArgs {
    /// The checks this run makes, each once, in the order [`Check`] declares
    /// them, whatever order the command line names them in.
    #[must_use]
    pub fn selected(&self) -> Vec<Check> {
        let named: &[Check] = if self.checks.is_empty() { &Check::DEFAULT } else { &self.checks };
        Check::value_variants()
            .iter()
            .copied()
            .filter(|check| self.all || named.contains(check))
            .collect()
    }
}

/// A check `check` runs by name, as `cargo deny check` runs its named checks.
/// Names add up and never overlap.
///
/// Not `#[non_exhaustive]`: the binary matches every check, so a new one
/// fails its build until it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Check {
    /// Every pending fragment parses, and `bump` would accept it.
    Fragments,
    /// Every served file and pin matches what `render` writes.
    Served,
    /// Each declared manifest version matches the default branch, outside the
    /// Version PR.
    Versions,
    /// Each crates.io crate the default branch has exists and lists every
    /// login `owners` names; reports whether its newest version came through
    /// trusted publishing. On a pull request or a merge group it also fails
    /// while a version the default branch has is not fully released, and
    /// then needs `GITHUB_TOKEN`; elsewhere that is a notice.
    Registry,
    /// Each crates.io crate has a trusted publisher naming this repository and
    /// `release_workflow`. Needs an owner's token in `VERCTL_OWNER_TOKEN`.
    Trust,
}

impl Check {
    /// The checks a bare `check` runs: both need only the checkout, with no
    /// network and no token.
    pub const DEFAULT: [Self; 2] = [Self::Fragments, Self::Served];
}

/// Opt-out auto-merge flags for prerelease-only Version PRs.
#[derive(Debug, Default, Args)]
#[non_exhaustive]
pub struct AutoMergeArgs {
    /// Enable GitHub auto-merge on the Version PR when every bumped package
    /// targets a prerelease version. Refuses the Actions job token; skips
    /// without a `required_status_checks` ruleset.
    #[arg(long, overrides_with = "no_auto_merge_prerelease")]
    pub auto_merge_prerelease: bool,
    /// Leave prerelease-only Version PRs for manual merge. Opposite of
    /// `--auto-merge-prerelease`.
    #[arg(long, overrides_with = "auto_merge_prerelease")]
    pub no_auto_merge_prerelease: bool,
}

/// Arguments of `bump`.
#[derive(Debug, Args)]
#[non_exhaustive]
pub struct BumpArgs {
    /// Directory of fragments. Defaults to .changeset.
    #[arg(short = 'd', long, default_value = ".changeset", value_hint = clap::ValueHint::DirPath)]
    pub dir: PathBuf,
    /// Package map. Discovers .config/ver.{toml,yaml,yml,jsonc,json} when
    /// omitted.
    #[arg(short = 'c', long, value_hint = clap::ValueHint::FilePath)]
    pub config: Option<PathBuf>,
    /// The shared `--dry-run` flag.
    #[command(flatten)]
    pub dry: DryRunArgs,
    /// Open or update the Version PR. Uses `GITHUB_TOKEN` / `GH_TOKEN` (not
    /// `gh`).
    #[arg(short = 'p', long, overrides_with = "no_pr")]
    pub pr: bool,
    /// Write files only. This is the default. Opposite of --pr.
    #[arg(short = 'P', long, overrides_with = "pr")]
    pub no_pr: bool,
    /// Auto-merge flags for prerelease-only Version PRs.
    #[command(flatten)]
    pub auto_merge: AutoMergeArgs,
    /// Start or switch targeted packages to this prerelease tag (lowercase
    /// ASCII letters, such as `rc`). Cannot be combined with `--promote`.
    #[arg(long, value_name = "TAG", value_parser = parse_prerelease_tag)]
    pub prerelease: Option<Prerelease>,
    /// Promote targeted prerelease packages back to their stable versions.
    /// Cannot be combined with `--prerelease`.
    #[arg(long)]
    pub promote: bool,
    /// Scope `--prerelease` or `--promote` to named packages (repeatable or
    /// comma-separated). Applies to all declared packages when omitted.
    #[arg(long = "package", value_name = "NAME", value_delimiter = ',')]
    pub packages: Vec<String>,
}

fn parse_prerelease_tag(raw: &str) -> Result<Prerelease, String> {
    Prerelease::new(raw).map_err(|error| format!("{error:#}"))
}

impl BumpArgs {
    /// `true` when the operator asked to open a Version PR.
    #[must_use]
    pub fn open_pr(&self) -> bool {
        self.pr
    }

    /// `true` when the operator asked to auto-merge prerelease-only Version
    /// PRs.
    #[must_use]
    pub const fn auto_merge_prerelease(&self) -> bool {
        self.auto_merge.auto_merge_prerelease
    }

    /// Whether `--dry-run` was given.
    #[must_use]
    pub fn dry_run(&self) -> bool {
        self.dry.dry_run
    }

    /// Whether `bump` applies writes or only previews them.
    #[must_use]
    pub fn writes(&self) -> Writes {
        if self.dry_run() { Writes::DryRun } else { Writes::Apply }
    }
}

#[cfg(test)]
mod tests;
