//! Reconciliation planner, tailored next-step generator, and file writer for
//! `ver init`.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use super::render::{
    render_changeset_readme, render_mise_toml, render_packslip_manifest, render_release_workflow,
    render_ver_config,
};
use super::{
    AppliedInit, ConflictPolicy, FileAction, FileSelection, InitOptions, InitPlan, NextStep,
    PackageEcosystem, PackslipMode, PlannedFile, RepoInspection,
};
use crate::Writes;

const WORKFLOW_PATH: &str = ".github/workflows/release.yml";
const MISE_PATH: &str = "mise.toml";
const PACKSLIP_MANIFEST_PATH: &str = ".config/packslip.toml";
const CHANGESET_README_PATH: &str = ".changeset/README.md";

/// Reconcile `options` against `inspection` on disk and return a validated
/// [`InitPlan`] without writing any files.
///
/// # Errors
///
/// Returns an error when the generated `.config/ver.*` fails schema validation,
/// when an existing `mise.toml` cannot be parsed, or when reading an existing
/// file fails.
pub fn plan(inspection: &RepoInspection, options: &InitOptions) -> Result<InitPlan> {
    let mut files = Vec::new();
    let mut notices = inspection.notices.clone();

    let config_path = options.config_format.path();
    let config_contents = render_ver_config(inspection, options)?;
    if let Some(existing_cfg) = &inspection.existing.ver_config
        && existing_cfg != config_path
    {
        notices.push(format!(
            "repository already has {existing_cfg}; having two .config/ver.* files fails `ver` config discovery"
        ));
    }
    files.push(reconcile_generated(
        &inspection.root,
        config_path,
        config_contents,
        options.conflict_policy,
        "verctl release configuration",
    )?);

    if options.mise == FileSelection::Include {
        let existing_mise = read_existing(&inspection.root, MISE_PATH)?;
        let packslip_mode = effective_packslip(options);
        let rendered_mise = render_mise_toml(
            existing_mise.as_deref(),
            &options.verctl_version,
            packslip_mode,
        )?;
        let (action, summary) = match existing_mise.as_deref() {
            None => (
                FileAction::Create,
                "create mise.toml with lazy ver tool".to_owned(),
            ),
            Some(current) if current == rendered_mise => (
                FileAction::Unchanged,
                "mise.toml already pins verctl".to_owned(),
            ),
            Some(_) => (
                FileAction::Update,
                "surgically add/update ver tool in mise.toml".to_owned(),
            ),
        };
        files.push(PlannedFile {
            path: MISE_PATH.to_owned(),
            action,
            summary,
            contents: rendered_mise,
        });
    }

    if options.workflow == FileSelection::Include {
        let workflow_contents = render_release_workflow(inspection, options);
        files.push(reconcile_generated(
            &inspection.root,
            WORKFLOW_PATH,
            workflow_contents,
            options.conflict_policy,
            "reusable verctl release workflow caller",
        )?);
    }

    if effective_packslip(options) == PackslipMode::Enabled {
        let bin = options
            .asset_bin
            .as_deref()
            .or_else(|| inspection.primary_binary())
            .or_else(|| inspection.packages.first().map(|pkg| pkg.name.as_str()))
            .unwrap_or("app");
        let packslip_contents = render_packslip_manifest(bin);
        files.push(reconcile_generated(
            &inspection.root,
            PACKSLIP_MANIFEST_PATH,
            packslip_contents,
            options.conflict_policy,
            "packslip release manifest",
        )?);
    }

    if options.changeset == FileSelection::Include && !inspection.existing.has_changeset_dir {
        let readme = render_changeset_readme(inspection);
        files.push(reconcile_generated(
            &inspection.root,
            CHANGESET_README_PATH,
            readme,
            options.conflict_policy,
            "starter .changeset directory and README",
        )?);
    }

    let next_steps = build_next_steps(inspection, options, &files);

    Ok(InitPlan {
        root: inspection.root.clone(),
        files,
        notices,
        next_steps,
    })
}

/// Apply `init_plan` to disk when `writes` is [`Writes::Apply`], or leave disk
/// untouched under [`Writes::DryRun`].
///
/// # Errors
///
/// Returns an error when creating parent directories or writing any planned
/// file fails.
pub fn apply(init_plan: &InitPlan, writes: Writes) -> Result<AppliedInit> {
    if writes.is_dry_run() {
        return Ok(AppliedInit {
            written: Vec::new(),
            dry_run: true,
        });
    }
    let mut written = Vec::new();
    for file in &init_plan.files {
        if !file.action.writes_file() {
            continue;
        }
        let target = init_plan.root.join(&file.path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create directory {}", parent.display()))?;
        }
        fs::write(&target, &file.contents)
            .with_context(|| format!("write {}", target.display()))?;
        written.push(file.path.clone());
    }
    Ok(AppliedInit {
        written,
        dry_run: false,
    })
}

fn effective_packslip(options: &InitOptions) -> PackslipMode {
    if options.packslip == PackslipMode::Enabled && !options.targets.is_empty() {
        PackslipMode::Enabled
    } else {
        PackslipMode::Disabled
    }
}

fn read_existing(root: &Path, rel: &str) -> Result<Option<String>> {
    let full = root.join(rel);
    if !full.is_file() {
        return Ok(None);
    }
    let text =
        fs::read_to_string(&full).with_context(|| format!("read existing {}", full.display()))?;
    Ok(Some(text))
}

fn reconcile_generated(
    root: &Path,
    rel: &str,
    contents: String,
    conflict: ConflictPolicy,
    label: &str,
) -> Result<PlannedFile> {
    let existing = read_existing(root, rel)?;
    let (action, summary) = match existing.as_deref() {
        None => (FileAction::Create, format!("create {label}")),
        Some(current) if current == contents => {
            (FileAction::Unchanged, format!("{label} is up to date"))
        }
        Some(_) => match conflict {
            ConflictPolicy::Keep => (
                FileAction::Skip,
                format!("existing {label} differs; rerun with --force to replace"),
            ),
            ConflictPolicy::Overwrite => (FileAction::Overwrite, format!("replace {label}")),
        },
    };
    Ok(PlannedFile {
        path: rel.to_owned(),
        action,
        summary,
        contents,
    })
}

fn build_next_steps(
    inspection: &RepoInspection,
    options: &InitOptions,
    files: &[PlannedFile],
) -> Vec<NextStep> {
    let mut steps = Vec::new();

    if files
        .iter()
        .any(|file| file.path == MISE_PATH && file.action.writes_file())
    {
        steps.push(NextStep {
            title: "Lock mise tools".to_owned(),
            detail: "Run `mise lock` so CI's `mise install --locked` resolves ver".to_owned(),
        });
    }

    if files
        .iter()
        .any(|file| file.path == WORKFLOW_PATH && file.action.writes_file())
    {
        if options.workflow_ref.is_none() {
            steps.push(NextStep {
                title: "Pin release.yml SHA".to_owned(),
                detail: format!(
                    "Replace `@v{}` in {WORKFLOW_PATH} with the 40-character commit SHA of that tag",
                    options.verctl_version
                ),
            });
        }
        steps.push(NextStep {
            title: "Configure Version PR App secrets".to_owned(),
            detail: "Add repository secrets `CHANGESET_VERSION_APP_CLIENT_ID` and `CHANGESET_VERSION_APP_PRIVATE_KEY` so Version PRs trigger CI workflows".to_owned(),
        });
    }

    append_registry_steps(&mut steps, inspection, options);

    let wrote_packslip = files
        .iter()
        .any(|file| file.path == PACKSLIP_MANIFEST_PATH && file.action.writes_file());
    let verify_detail = if wrote_packslip {
        "Stage `.config/packslip.toml` in git, run `ver check`, and add your first `.changeset/<slug>.md` fragment on your next PR"
    } else {
        "Run `ver check` and add your first `.changeset/<slug>.md` fragment on your next PR"
    };
    steps.push(NextStep {
        title: "Verify configuration".to_owned(),
        detail: verify_detail.to_owned(),
    });
    steps
}

fn append_registry_steps(
    steps: &mut Vec<NextStep>,
    inspection: &RepoInspection,
    options: &InitOptions,
) {
    let selected: Vec<_> = inspection
        .packages
        .iter()
        .filter(|pkg| {
            options.selected_packages.is_empty()
                || options
                    .selected_packages
                    .iter()
                    .any(|name| name == &pkg.name)
        })
        .collect();

    let publishes_cargo = selected.iter().any(|pkg| {
        let publisher = options
            .publisher_override
            .as_deref()
            .unwrap_or(pkg.inferred_publisher.as_str());
        pkg.ecosystem == PackageEcosystem::Cargo && publisher == "cargo"
    });
    if publishes_cargo {
        let repo_hint = inspection.remote.as_ref().map_or_else(
            || "your GitHub repository and `release.yml`".to_owned(),
            |repo| format!("`{}/{}` and workflow `release.yml`", repo.owner, repo.name),
        );
        let first_crate = selected
            .iter()
            .find(|pkg| pkg.ecosystem == PackageEcosystem::Cargo)
            .map_or("<crate>", |pkg| pkg.name.as_str());
        steps.push(NextStep {
            title: "Configure crates.io trusted publishing".to_owned(),
            detail: format!(
                "Run `ver release bootstrap` for unpublished crates, or register {repo_hint} at https://crates.io/crates/{first_crate}/settings/trusted-publishing"
            ),
        });
    }

    let publishes_npm = selected.iter().any(|pkg| {
        let publisher = options
            .publisher_override
            .as_deref()
            .unwrap_or(pkg.inferred_publisher.as_str());
        pkg.ecosystem == PackageEcosystem::Npm && publisher != "none"
    });
    if publishes_npm {
        steps.push(NextStep {
            title: "Configure npm publishing".to_owned(),
            detail: "Run `ver release bootstrap` for new public npm packages or configure GitHub Packages permissions".to_owned(),
        });
    }
}
