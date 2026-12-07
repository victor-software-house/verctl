use std::env;
use std::io::{self, Read, Write};

use anyhow::{Context, Result, bail};
use verctl::Writes;
use verctl::cli::InitArgs;
use verctl::config::Prerelease;
use verctl::init::{
    self, AppliedInit, BuiltinTarget, ConfigFormat, ConflictPolicy, FileAction, FileSelection,
    InitOptions, InitPlan, PackageEcosystem, PackslipMode, RepoInspection,
};

use crate::presentation::{InitFileRow, InitNextStepRow, InitPackageRow, InitReport};
use crate::prompt::{Choice, ConfirmDefault, PromptError, Rail, RawGuard, RawStdin, StyleMode};

/// Execution mode resolved by `main` from output format, flags, and TTY state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InitSession {
    /// Interactive terminal wizard rendered on `stderr`.
    Interactive(StyleMode),
    /// Non-interactive mode (`--yes`, explicit flags, non-TTY, or machine
    /// format).
    NonInteractive,
}

/// How [`InitReport`] was rendered for the operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RenderTarget {
    /// Rendered directly via the interactive terminal rail.
    InteractiveRail,
    /// Rendered by `ctl-core`'s `Present` / machine-format pipeline.
    Document,
}

/// Auxiliary repository files offered in the interactive customize flow.
#[derive(Clone, Copy)]
enum AuxFile {
    Mise,
    Workflow,
    Changeset,
}

/// Optional build-time commit SHA baked in by `crates/cli/build.rs`.
fn build_sha() -> Option<&'static str> {
    option_env!("VERCTL_BUILD_SHA").filter(|sha| !sha.is_empty())
}

pub(crate) fn init_report(args: &InitArgs, session: InitSession) -> Result<InitReport> {
    let start = if let Some(path) = &args.path {
        path.clone()
    } else {
        env::current_dir().context("resolve current directory")?
    };
    let inspection = init::inspect(&start)?;
    if inspection.packages.is_empty() {
        bail!(
            "no supported package manifests found in {}: expected Cargo.toml, package.json, pnpm-workspace.yaml, pyproject.toml, go.mod, or VERSION",
            inspection.root.display()
        );
    }

    match session {
        InitSession::NonInteractive => run_non_interactive(&inspection, args),
        InitSession::Interactive(style) => {
            let _raw = RawGuard::enter().context("enter terminal raw mode")?;
            let mut rail = Rail::interactive(RawStdin, io::stderr(), style);
            drive_interactive(
                &mut rail,
                &inspection,
                args,
                env!("CARGO_PKG_VERSION"),
                build_sha(),
            )
        }
    }
}

fn run_non_interactive(inspection: &RepoInspection, args: &InitArgs) -> Result<InitReport> {
    if !args.is_non_interactive() {
        bail!(
            "ver init needs an interactive terminal; pass --yes (-y) to accept detected defaults or supply explicit flags (see `ver init --help`)"
        );
    }
    let options = args.to_options(inspection, env!("CARGO_PKG_VERSION"), build_sha());
    let init_plan = init::plan(inspection, &options)?;
    let applied = init::apply(&init_plan, args.writes())?;
    Ok(build_report(
        inspection,
        &init_plan,
        applied,
        args.writes(),
        RenderTarget::Document,
    ))
}

fn drive_interactive<R: Read, W: Write>(
    rail: &mut Rail<R, W>,
    inspection: &RepoInspection,
    args: &InitArgs,
    verctl_version: &str,
    release_sha: Option<&str>,
) -> Result<InitReport> {
    match run_wizard(rail, inspection, args, verctl_version, release_sha) {
        Ok(report) => Ok(report),
        Err(WizardOutcome::Cancelled) => {
            let _ = rail.outro_cancel("Canceled. No files were written.");
            bail!("init canceled");
        }
        Err(WizardOutcome::Failed(error)) => Err(error),
    }
}

enum WizardOutcome {
    Cancelled,
    Failed(anyhow::Error),
}

impl From<PromptError> for WizardOutcome {
    fn from(error: PromptError) -> Self {
        match error {
            PromptError::Cancelled => Self::Cancelled,
            PromptError::Io(io_error) => Self::Failed(io_error.into()),
        }
    }
}

impl From<anyhow::Error> for WizardOutcome {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

fn run_wizard<R: Read, W: Write>(
    rail: &mut Rail<R, W>,
    inspection: &RepoInspection,
    args: &InitArgs,
    verctl_version: &str,
    release_sha: Option<&str>,
) -> Result<InitReport, WizardOutcome> {
    rail.intro(&format!("ver init {verctl_version}"))?;
    rail.note("Detected repository", &detected_summary_lines(inspection))?;

    let mut options = inspection.recommended_options(verctl_version, release_sha);
    let use_defaults = rail.confirm("Use recommended defaults?", ConfirmDefault::Yes)?;
    if !use_defaults {
        customize_options(rail, inspection, &mut options)?;
    }

    let mut init_plan = init::plan(inspection, &options)?;
    let has_skipped = init_plan
        .files
        .iter()
        .any(|file| file.action == FileAction::Skip);
    if has_skipped {
        rail.note("Planned changes", &plan_preview_lines(&init_plan))?;
        let overwrite = rail.confirm("Overwrite existing differing files?", ConfirmDefault::No)?;
        if overwrite {
            options.conflict_policy = ConflictPolicy::Overwrite;
            init_plan = init::plan(inspection, &options)?;
        }
    } else {
        rail.note("Planned changes", &plan_preview_lines(&init_plan))?;
    }

    if !args.dry_run() {
        let confirmed = rail.confirm("Write these changes?", ConfirmDefault::Yes)?;
        if !confirmed {
            rail.outro_cancel("No files written.")?;
            return Ok(build_cancelled_report(
                inspection,
                &init_plan,
                args.writes(),
            ));
        }
    }

    let applied = init::apply(&init_plan, args.writes())?;
    let next_lines: Vec<String> = init_plan
        .next_steps
        .iter()
        .map(|step| format!("{}: {}", step.title, step.detail))
        .collect();
    if !next_lines.is_empty() {
        rail.note("Next steps", &next_lines)?;
    }
    if args.dry_run() {
        rail.outro("Dry run complete — nothing written.")?;
    } else {
        rail.outro("Configured verctl.")?;
    }

    Ok(build_report(
        inspection,
        &init_plan,
        applied,
        args.writes(),
        RenderTarget::InteractiveRail,
    ))
}

fn customize_options<R: Read, W: Write>(
    rail: &mut Rail<R, W>,
    inspection: &RepoInspection,
    options: &mut InitOptions,
) -> Result<(), WizardOutcome> {
    if inspection.packages.len() > 1 {
        let pkg_choices: Vec<Choice<String>> = inspection
            .packages
            .iter()
            .map(|pkg| {
                let version = pkg.version.as_deref().unwrap_or("unversioned");
                Choice::new(pkg.name.clone(), format!("{} ({})", pkg.name, pkg.path))
                    .hint(format!("{version} · {}", pkg.inferred_publisher))
                    .checked()
            })
            .collect();
        let chosen = rail.multiselect("Packages to manage", &pkg_choices)?;
        if !chosen.is_empty() {
            options.selected_packages = chosen;
        }
    }

    let format_choices = vec![
        Choice::new(ConfigFormat::Toml, ".config/ver.toml").hint("recommended"),
        Choice::new(ConfigFormat::Yaml, ".config/ver.yaml"),
        Choice::new(ConfigFormat::Jsonc, ".config/ver.jsonc"),
    ];
    let initial_format = match options.config_format {
        ConfigFormat::Toml => 0,
        ConfigFormat::Yaml => 1,
        ConfigFormat::Jsonc => 2,
    };
    options.config_format = rail.select("Config file format", &format_choices, initial_format)?;

    customize_publishing(rail, inspection, options)?;
    customize_assets_and_files(rail, inspection, options)?;
    Ok(())
}

fn customize_publishing<R: Read, W: Write>(
    rail: &mut Rail<R, W>,
    inspection: &RepoInspection,
    options: &mut InitOptions,
) -> Result<(), WizardOutcome> {
    let publisher_choices = vec![
        Choice::new(None, "Keep detected publisher(s)").hint("recommended"),
        Choice::new(Some("cargo".to_owned()), "cargo (crates.io)"),
        Choice::new(Some("bun".to_owned()), "bun (npm / GitHub Packages)"),
        Choice::new(Some("npm".to_owned()), "npm"),
        Choice::new(Some("none".to_owned()), "none (GitHub Release only)"),
    ];
    options.publisher_override = rail.select("Package publisher", &publisher_choices, 0)?;

    let uses_cargo = options.publisher_override.as_deref() == Some("cargo")
        || (options.publisher_override.is_none()
            && inspection
                .packages
                .iter()
                .any(|pkg| pkg.inferred_publisher == "cargo"));
    if uses_cargo {
        let raw_owners = rail.input(
            "crates.io owners (comma-separated, optional)",
            "github:org:team or login",
            "",
        )?;
        options.owners = raw_owners
            .split(',')
            .map(str::trim)
            .filter(|owner| !owner.is_empty())
            .map(str::to_owned)
            .collect();
    }

    let raw_prerelease = rail.input("Prerelease channel (optional)", "e.g. rc", "")?;
    if !raw_prerelease.is_empty() {
        options.prerelease = Some(
            Prerelease::new(&raw_prerelease)
                .map_err(|error| WizardOutcome::Failed(error.context("invalid prerelease tag")))?,
        );
    }
    Ok(())
}

fn customize_assets_and_files<R: Read, W: Write>(
    rail: &mut Rail<R, W>,
    inspection: &RepoInspection,
    options: &mut InitOptions,
) -> Result<(), WizardOutcome> {
    let has_cargo = inspection
        .packages
        .iter()
        .any(|pkg| pkg.ecosystem == PackageEcosystem::Cargo);
    if has_cargo {
        let target_choices: Vec<Choice<BuiltinTarget>> = BuiltinTarget::ALL
            .iter()
            .copied()
            .map(|target| {
                let choice = Choice::new(target, target.as_str()).hint(target.hint());
                if options.targets.contains(&target) { choice.checked() } else { choice }
            })
            .collect();
        options.targets = rail.multiselect("Binary release targets", &target_choices)?;
        if options.targets.is_empty() {
            options.packslip = PackslipMode::Disabled;
        } else {
            let enable_packslip = rail.confirm(
                "Generate .config/packslip.toml with Sigstore attestation?",
                ConfirmDefault::Yes,
            )?;
            options.packslip =
                if enable_packslip { PackslipMode::Enabled } else { PackslipMode::Disabled };
        }
    }

    let aux_choices = vec![
        Choice::new(AuxFile::Mise, "mise.toml")
            .hint(if inspection.existing.mise.is_present() {
                "merge verctl pin"
            } else {
                "create with verctl pin"
            })
            .checked(),
        Choice::new(AuxFile::Workflow, ".github/workflows/release.yml")
            .hint("reusable release workflow")
            .checked(),
        Choice::new(AuxFile::Changeset, ".changeset/README.md")
            .hint("fragment author guide")
            .checked(),
    ];
    let chosen_aux = rail.multiselect("Repository files to manage", &aux_choices)?;
    options.mise = if chosen_aux.iter().any(|item| matches!(item, AuxFile::Mise)) {
        FileSelection::Include
    } else {
        FileSelection::Exclude
    };
    options.workflow = if chosen_aux
        .iter()
        .any(|item| matches!(item, AuxFile::Workflow))
    {
        FileSelection::Include
    } else {
        FileSelection::Exclude
    };
    options.changeset = if chosen_aux
        .iter()
        .any(|item| matches!(item, AuxFile::Changeset))
    {
        FileSelection::Include
    } else {
        FileSelection::Exclude
    };
    Ok(())
}

fn detected_summary_lines(inspection: &RepoInspection) -> Vec<String> {
    let mut lines = vec![format!("Root: {}", inspection.root.display())];
    if let Some(remote) = &inspection.remote {
        lines.push(format!("Remote: {}/{}", remote.owner, remote.name));
    }
    for pkg in &inspection.packages {
        let extra = if pkg.binaries.is_empty() {
            String::new()
        } else {
            format!(" · bins: {}", pkg.binaries.join(", "))
        };
        let version = pkg.version.as_deref().unwrap_or("unversioned");
        lines.push(format!(
            "Package: {} {version} ({}, publisher: {}){extra}",
            pkg.name, pkg.path, pkg.inferred_publisher
        ));
    }
    if let Some(existing) = &inspection.existing.ver_config {
        lines.push(format!("Existing config: {existing}"));
    }
    for competing in &inspection.existing.competing_tools {
        lines.push(format!("Notice: {competing}"));
    }
    lines
}

fn plan_preview_lines(plan: &InitPlan) -> Vec<String> {
    plan.files
        .iter()
        .map(|file| {
            format!(
                "{:<9}  {}  ({})",
                file.action.as_str(),
                file.path,
                file.summary
            )
        })
        .collect()
}

fn build_report(
    inspection: &RepoInspection,
    plan: &InitPlan,
    applied: AppliedInit,
    writes: Writes,
    target: RenderTarget,
) -> InitReport {
    let skipped = plan
        .files
        .iter()
        .filter(|file| file.action == FileAction::Skip)
        .map(|file| file.path.clone())
        .collect();
    let unchanged = plan
        .files
        .iter()
        .filter(|file| file.action == FileAction::Unchanged)
        .map(|file| file.path.clone())
        .collect();
    InitReport {
        root: inspection.root.display().to_string(),
        remote: inspection
            .remote
            .as_ref()
            .map(|repo| format!("{}/{}", repo.owner, repo.name)),
        packages: package_rows(inspection),
        files: file_rows(plan),
        written: applied.written,
        skipped,
        unchanged,
        dry_run: writes == Writes::DryRun,
        cancelled: false,
        notices: plan.notices.clone(),
        next_steps: next_step_rows(plan),
        rendered_interactively: target == RenderTarget::InteractiveRail,
    }
}

fn build_cancelled_report(
    inspection: &RepoInspection,
    plan: &InitPlan,
    writes: Writes,
) -> InitReport {
    InitReport {
        root: inspection.root.display().to_string(),
        remote: inspection
            .remote
            .as_ref()
            .map(|repo| format!("{}/{}", repo.owner, repo.name)),
        packages: package_rows(inspection),
        files: file_rows(plan),
        written: Vec::new(),
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: writes == Writes::DryRun,
        cancelled: true,
        notices: plan.notices.clone(),
        next_steps: Vec::new(),
        rendered_interactively: true,
    }
}

fn package_rows(inspection: &RepoInspection) -> Vec<InitPackageRow> {
    inspection
        .packages
        .iter()
        .map(|pkg| InitPackageRow {
            name: pkg.name.clone(),
            version: pkg.version.clone().unwrap_or_else(|| "-".to_owned()),
            via: pkg.inferred_publisher.clone(),
        })
        .collect()
}

fn file_rows(plan: &InitPlan) -> Vec<InitFileRow> {
    plan.files
        .iter()
        .map(|file| InitFileRow {
            path: file.path.clone(),
            action: file.action.as_str().to_owned(),
            detail: file.summary.clone(),
        })
        .collect()
}

fn next_step_rows(plan: &InitPlan) -> Vec<InitNextStepRow> {
    plan.next_steps
        .iter()
        .map(|step| InitNextStepRow {
            label: step.title.clone(),
            command: step.detail.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
