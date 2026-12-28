use std::{
    env,
    io::{Read, Write},
};

use anyhow::{Context, Result, bail};
use ctl_core::{
    prelude::{ColorMode, Column, Document, Fields, Notice, NoticeLevel, Table},
    prompt::{
        Choice, Confirm, Form, Input, MultiSelect, PromptError, PromptOptions, PromptSession,
        Select,
    },
};
use verctl::{
    Writes,
    cli::InitArgs,
    config::Prerelease,
    init::{
        self, AppliedInit, BuiltinTarget, ConfigFormat, ConflictPolicy, FileAction, FileSelection,
        InitOptions, InitPlan, PackageEcosystem, PackslipMode, RepoInspection,
    },
};

use crate::presentation::{InitFileRow, InitNextStepRow, InitPackageRow, InitReport};

/// Execution mode resolved by `main` from output format, flags, and TTY state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InitSession {
    /// Interactive terminal wizard rendered on `stderr`.
    Interactive(ColorMode),
    /// Non-interactive mode (`--yes`, explicit flags, non-TTY, or machine
    /// format).
    NonInteractive,
}

/// How [`InitReport`] was rendered for the operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RenderTarget {
    /// Rendered directly via `ctl-core`'s interactive prompt rail.
    InteractiveRail,
    /// Rendered by `ctl-core`'s `Present` / machine-format pipeline.
    Document,
}

/// Auxiliary repository files offered in the interactive customize flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AuxFile {
    Mise,
    Workflow,
    Changeset,
}

/// Owned state threaded across `ctl-core`'s multi-step [`Form`].
#[derive(Clone, Debug)]
struct CustomizeState {
    inspection: RepoInspection,
    options: InitOptions,
}

/// Optional build-time commit SHA baked in by `crates/cli/build.rs`.
fn build_sha() -> Option<&'static str> {
    option_env!("VERCTL_BUILD_SHA").filter(|sha| !sha.is_empty())
}

pub(crate) fn init_report(args: &InitArgs, session: InitSession) -> Result<InitReport> {
    let start = args.path.clone().map_or_else(
        || env::current_dir().context("resolve current directory"),
        Ok,
    )?;
    let inspection = init::inspect(&start)?;
    if inspection.packages.is_empty() {
        bail!(
            "no supported package manifests found in {}: expected Cargo.toml, package.json, pnpm-workspace.yaml, pyproject.toml, go.mod, or VERSION",
            inspection.root.display()
        );
    }

    match session {
        InitSession::NonInteractive => run_non_interactive(&inspection, args),
        InitSession::Interactive(color) => {
            let mut prompt = PromptSession::stderr(PromptOptions::new().color(color))
                .context("open interactive prompt session")?;
            drive_interactive(
                &mut prompt,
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
    session: &mut PromptSession<R, W>,
    inspection: &RepoInspection,
    args: &InitArgs,
    verctl_version: &str,
    release_sha: Option<&str>,
) -> Result<InitReport> {
    match run_wizard(session, inspection, args, verctl_version, release_sha) {
        Ok(report) => Ok(report),
        Err(WizardOutcome::Cancelled) => {
            let _ = session.outro_cancel("Canceled. No files were written.");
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
        if error == PromptError::Cancelled {
            Self::Cancelled
        } else {
            Self::Failed(error.into())
        }
    }
}

impl From<anyhow::Error> for WizardOutcome {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

fn run_wizard<R: Read, W: Write>(
    session: &mut PromptSession<R, W>,
    inspection: &RepoInspection,
    args: &InitArgs,
    verctl_version: &str,
    release_sha: Option<&str>,
) -> Result<InitReport, WizardOutcome> {
    session.intro("ver init", Some(&format!("v{verctl_version}")))?;
    session.document("Detected repository", &detected_document(inspection))?;

    let mut options = inspection.recommended_options(verctl_version, release_sha);
    let use_defaults = session.ask(Confirm::new("Use recommended defaults?").default_yes())?;
    if !use_defaults {
        options = customize_options(session, inspection, options)?;
    }

    let mut init_plan = init::plan(inspection, &options)?;
    session.document("Planned changes", &plan_document(&init_plan))?;
    let has_skipped = init_plan
        .files
        .iter()
        .any(|file| file.action == FileAction::Skip);
    if has_skipped {
        let overwrite =
            session.ask(Confirm::new("Overwrite existing differing files?").default_no())?;
        if overwrite {
            options.conflict_policy = ConflictPolicy::Overwrite;
            init_plan = init::plan(inspection, &options)?;
            session.document("Updated changes", &plan_document(&init_plan))?;
        }
    }

    if !args.dry_run() {
        let confirmed = session.ask(Confirm::new("Write these changes?").default_yes())?;
        if !confirmed {
            session.outro_cancel("No files written.")?;
            return Ok(build_cancelled_report(
                inspection,
                &init_plan,
                args.writes(),
            ));
        }
    }

    let applied = init::apply(&init_plan, args.writes())?;
    if !init_plan.next_steps.is_empty() {
        session.document("Next steps", &next_steps_document(&init_plan))?;
    }
    if args.dry_run() {
        session.outro("Dry run complete; nothing written.")?;
    } else {
        session.outro("Configured verctl.")?;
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
    session: &mut PromptSession<R, W>,
    inspection: &RepoInspection,
    options: InitOptions,
) -> Result<InitOptions, WizardOutcome> {
    let initial = CustomizeState {
        inspection: inspection.clone(),
        options,
    };

    let final_state = Form::new(initial)
        .ask_step_when(
            |state| state.inspection.packages.len() > 1,
            build_packages_step,
            |state, chosen| {
                if !chosen.is_empty() {
                    state.options.selected_packages = chosen;
                }
            },
        )
        .ask_step(build_format_step, |state, format| {
            state.options.config_format = format;
        })
        .ask_step(build_publisher_step, |state, publisher| {
            state.options.publisher_override = publisher;
            if !uses_cargo_publisher(state) {
                state.options.owners.clear();
            }
        })
        .ask_step_when(uses_cargo_publisher, build_owners_step, |state, raw| {
            state.options.owners = parse_owners(&raw);
        })
        .ask_step(build_prerelease_step, |state, raw| {
            let trimmed = raw.trim();
            state.options.prerelease =
                if trimmed.is_empty() { None } else { Prerelease::new(trimmed).ok() };
        })
        .ask_step_when(has_cargo_package, build_targets_step, |state, targets| {
            state.options.targets = targets;
            if state.options.targets.is_empty() {
                state.options.packslip = PackslipMode::Disabled;
            }
        })
        .ask_step_when(
            |state| has_cargo_package(state) && !state.options.targets.is_empty(),
            build_packslip_step,
            |state, enabled| {
                state.options.packslip =
                    if enabled { PackslipMode::Enabled } else { PackslipMode::Disabled };
            },
        )
        .ask_step(build_aux_files_step, |state, chosen| {
            state.options.mise = selection_for(&chosen, AuxFile::Mise);
            state.options.workflow = selection_for(&chosen, AuxFile::Workflow);
            state.options.changeset = selection_for(&chosen, AuxFile::Changeset);
        })
        .run(session)?;

    Ok(final_state.options)
}

fn build_packages_step(state: &CustomizeState) -> MultiSelect<String> {
    let choices: Vec<Choice<String>> = state
        .inspection
        .packages
        .iter()
        .map(|pkg| {
            let version = pkg.version.as_deref().unwrap_or("unversioned");
            let choice = Choice::new(pkg.name.clone(), format!("{} ({})", pkg.name, pkg.path))
                .hint(format!("{version} · {}", pkg.inferred_publisher));
            let selected = state.options.selected_packages.is_empty()
                || state
                    .options
                    .selected_packages
                    .iter()
                    .any(|name| name == &pkg.name);
            if selected { choice.preselected() } else { choice }
        })
        .collect();
    MultiSelect::new("Packages to manage", choices).required()
}

fn build_format_step(state: &CustomizeState) -> Select<ConfigFormat> {
    let choices = vec![
        Choice::new(ConfigFormat::Toml, ".config/ver.toml").hint("recommended"),
        Choice::new(ConfigFormat::Yaml, ".config/ver.yaml"),
        Choice::new(ConfigFormat::Jsonc, ".config/ver.jsonc"),
    ];
    let initial = match state.options.config_format {
        ConfigFormat::Toml => 0,
        ConfigFormat::Yaml => 1,
        ConfigFormat::Jsonc => 2,
    };
    Select::new("Config file format", choices).initial(initial)
}

fn build_publisher_step(state: &CustomizeState) -> Select<Option<String>> {
    let choices = vec![
        Choice::new(None, "Keep detected publisher(s)").hint("recommended"),
        Choice::new(Some("cargo".to_owned()), "cargo").hint("crates.io OIDC trusted publishing"),
        Choice::new(Some("bun".to_owned()), "bun").hint("npm / GitHub Packages"),
        Choice::new(Some("npm".to_owned()), "npm").hint("npm registry"),
        Choice::new(Some("none".to_owned()), "none").hint("GitHub Releases only"),
    ];
    let initial = match state.options.publisher_override.as_deref() {
        None => 0,
        Some("cargo") => 1,
        Some("bun") => 2,
        Some("npm") => 3,
        Some(_) => 4,
    };
    Select::new("Package publisher", choices).initial(initial)
}

fn build_owners_step(state: &CustomizeState) -> Input {
    let prompt = Input::new("crates.io owners (comma-separated, optional)")
        .placeholder("github:org:team or login")
        .validator(validate_owners);
    if state.options.owners.is_empty() {
        prompt
    } else {
        prompt.initial(state.options.owners.join(", "))
    }
}

fn build_prerelease_step(state: &CustomizeState) -> Input {
    let prompt = Input::new("Prerelease channel (optional)")
        .placeholder("e.g. rc")
        .validator(validate_prerelease);
    match &state.options.prerelease {
        Some(tag) => prompt.initial(tag.as_str()),
        None => prompt,
    }
}

fn build_targets_step(state: &CustomizeState) -> MultiSelect<BuiltinTarget> {
    let choices: Vec<Choice<BuiltinTarget>> = BuiltinTarget::ALL
        .iter()
        .copied()
        .map(|target| {
            let choice = Choice::new(target, target.as_str()).hint(target.hint());
            if state.options.targets.contains(&target) {
                choice.preselected()
            } else {
                choice
            }
        })
        .collect();
    MultiSelect::new("Binary release targets", choices)
}

fn build_packslip_step(state: &CustomizeState) -> Confirm {
    let prompt = Confirm::new("Generate .config/packslip.toml with Sigstore attestation?");
    if state.options.packslip == PackslipMode::Disabled {
        prompt.default_no()
    } else {
        prompt.default_yes()
    }
}

fn build_aux_files_step(state: &CustomizeState) -> MultiSelect<AuxFile> {
    let mise_hint = if state.inspection.existing.mise.is_present() {
        "merge verctl pin"
    } else {
        "create with verctl pin"
    };
    let mut mise = Choice::new(AuxFile::Mise, "mise.toml").hint(mise_hint);
    if state.options.mise == FileSelection::Include {
        mise = mise.preselected();
    }
    let mut workflow =
        Choice::new(AuxFile::Workflow, ".github/workflows/release.yml").hint("reusable workflow");
    if state.options.workflow == FileSelection::Include {
        workflow = workflow.preselected();
    }
    let mut changeset =
        Choice::new(AuxFile::Changeset, ".changeset/README.md").hint("fragment author guide");
    if state.options.changeset == FileSelection::Include {
        changeset = changeset.preselected();
    }
    MultiSelect::new(
        "Repository files to manage",
        vec![mise, workflow, changeset],
    )
}

fn has_cargo_package(state: &CustomizeState) -> bool {
    state
        .inspection
        .packages
        .iter()
        .any(|pkg| pkg.ecosystem == PackageEcosystem::Cargo)
}

fn uses_cargo_publisher(state: &CustomizeState) -> bool {
    state.options.publisher_override.as_deref() == Some("cargo")
        || (state.options.publisher_override.is_none()
            && state
                .inspection
                .packages
                .iter()
                .any(|pkg| pkg.inferred_publisher == "cargo"))
}

fn selection_for(chosen: &[AuxFile], target: AuxFile) -> FileSelection {
    if chosen.contains(&target) {
        FileSelection::Include
    } else {
        FileSelection::Exclude
    }
}

fn parse_owners(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|owner| !owner.is_empty())
        .map(str::to_owned)
        .collect()
}

fn validate_owners(raw: &str) -> Result<(), String> {
    for owner in parse_owners(raw) {
        if owner.chars().any(char::is_whitespace) {
            return Err(format!(
                "invalid owner {owner:?}; separate multiple owners with commas"
            ));
        }
    }
    Ok(())
}

fn validate_prerelease(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    Prerelease::new(trimmed)
        .map(|_| ())
        .map_err(|error| format!("{error:#}"))
}

fn detected_document(inspection: &RepoInspection) -> Document {
    let mut fields = Fields::new().row("root", inspection.root.display().to_string());
    if let Some(remote) = &inspection.remote {
        fields = fields.row("remote", format!("{}/{}", remote.owner, remote.name));
    }
    fields = fields.row("branch", inspection.default_branch.clone());
    if let Some(existing) = &inspection.existing.ver_config {
        fields = fields.row("existing config", existing.clone());
    }
    let bins: Vec<&str> = inspection
        .packages
        .iter()
        .flat_map(|pkg| pkg.binaries.iter().map(String::as_str))
        .collect();
    if !bins.is_empty() {
        fields = fields.row("binaries", bins.join(", "));
    }

    let packages = inspection.packages.iter().fold(
        Table::new([
            Column::id("name"),
            Column::text("version"),
            Column::text("via"),
        ]),
        |table, pkg| {
            table.row([
                pkg.name.clone(),
                pkg.version.clone().unwrap_or_else(|| "-".to_owned()),
                pkg.inferred_publisher.clone(),
            ])
        },
    );

    let mut doc = Document::new().fields(fields).table(packages);
    for competing in &inspection.existing.competing_tools {
        doc = doc.notice(Notice::new(NoticeLevel::Warning, competing.clone()));
    }
    for notice in &inspection.notices {
        doc = doc.notice(Notice::new(NoticeLevel::Warning, notice.clone()));
    }
    doc
}

fn plan_document(plan: &InitPlan) -> Document {
    let table = plan.files.iter().fold(
        Table::new([
            Column::code("action"),
            Column::text("path"),
            Column::text("detail"),
        ]),
        |table, file| {
            table.row([
                file.action.as_str().to_owned(),
                file.path.clone(),
                file.summary.clone(),
            ])
        },
    );
    Document::new().table(table)
}

fn next_steps_document(plan: &InitPlan) -> Document {
    let fields = plan.next_steps.iter().fold(Fields::new(), |fields, step| {
        fields.row(step.title.clone(), step.detail.clone())
    });
    Document::new().fields(fields)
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
