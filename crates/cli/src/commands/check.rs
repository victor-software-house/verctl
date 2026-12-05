use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use ctl_core::formatdoc;
use verctl::cli::{self, Check, CheckArgs, CiArgs, RenderArgs, SemverArgs};
use verctl::config::{self, Config};
use verctl::content::Inputs;
use verctl::{
    ci, forge, fragment, gate, pins, prepare, registry_check, registry_token, release,
    semver_check, templates, trust_check, versions,
};

use super::version::{display_paths, versions_for_templates};
use crate::presentation::{
    CheckReport, CheckResult, CiReport, RenderReport, SemverReport, VersionCheckReport,
};

pub(crate) fn semver_report(args: &SemverArgs) -> Result<SemverReport> {
    let config_path = config::resolve(args.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let fragments = fragment::load_dir(&args.dir)?;
    Ok(SemverReport {
        crates: semver_check::run(&config, &config::root_of(&config_path), &fragments)?,
        notices: Vec::new(),
    })
}

/// Each check [`CheckArgs::selected`] names, in order. A check that cannot
/// finish fails the run with its own error, and the checks after it do not
/// run.
pub(crate) fn check_report(args: &CheckArgs) -> Result<CheckReport> {
    let config_path = config::resolve(args.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let root = &config::root_of(&config_path);
    let checks = args
        .selected()
        .into_iter()
        .map(|check| match check {
            Check::Fragments => check_fragments(args, &config, root),
            Check::Served => check_served(root, &config).map(|()| CheckResult::Served),
            Check::Versions => {
                check_versions(args, &config, &config_path, root).map(CheckResult::Versions)
            }
            Check::Registry => {
                check_registry(args, &config, &config_path, root).map(CheckResult::Registry)
            }
            Check::Trust => trust_check::check_at(
                &config,
                &config_path,
                root,
                &args.crates_io_api,
                registry_token::owner_token().as_deref(),
            )
            .map(CheckResult::Trust),
        })
        .collect::<Result<_>>()?;
    Ok(CheckReport { checks })
}

/// The `registry` proofs and, after them, the release gate. The gate follows
/// the proofs because they fetch the default branch it reads.
fn check_registry(
    args: &CheckArgs,
    config: &Config,
    config_path: &Path,
    root: &Path,
) -> Result<registry_check::Report> {
    let settings = gate::Settings::new(
        &args.crates_io_index,
        Duration::from_secs(args.release_wait),
    );
    registry_check::registry_with_gate(config, config_path, root, &args.crates_io_api, &settings)
}

/// Fragments that parse and that `version` would accept. Every package they
/// name is declared, and no bump in them is refused.
fn check_fragments(args: &CheckArgs, config: &Config, root: &Path) -> Result<CheckResult> {
    let fragments = fragment::load_dir(&args.dir)?;
    let _ = fragment::load_release_header(&args.dir)?;
    if !fragments.is_empty() {
        release::validate_supersedes_graph(&fragments)?;
        prepare::plan(config, &fragments, root)?;
    }
    Ok(CheckResult::Fragments {
        ok: fragments.len(),
    })
}

/// Every template target and `pins` file that differs from what verctl would
/// write at the versions the manifests contain. One error lists them all, so
/// one run names every file to fix. It runs whether or not a fragment is
/// pending, so a hand edit fails here before the next release overwrites it.
fn check_served(root: &Path, config: &Config) -> Result<()> {
    let mut problems = Vec::new();
    if !config.pins.is_empty() {
        let versions = pins::current_versions(root, config)?;
        problems.extend(
            pins::stale(root, &config.pins, &versions)
                .into_iter()
                .map(|pin| format!("{}: {}", pin.file.display(), pin.problem)),
        );
    }
    if templates::any(root, &config.templates)? {
        let versions = release::served_versions(root, config, &[]);
        problems.extend(
            templates::drift(
                root,
                &config.templates,
                &config.pins,
                &versions,
                Some(&cli::operator_surface()),
            )?
            .into_iter()
            .map(|drift| {
                format!(
                    "{}: differs from what {} renders",
                    drift.target.display(),
                    drift.template.display()
                )
            }),
        );
    }
    if problems.is_empty() {
        return Ok(());
    }
    let count = problems.len();
    let list = problems.join("\n");
    bail!(
        "{}",
        formatdoc! {"
            {count} served file(s) differ from the versions on HEAD; run `verctl render` to write them:
            {list}"}
    );
}

/// Each declared manifest version against the merge-base of HEAD and the
/// default branch.
fn check_versions(
    args: &CheckArgs,
    config: &Config,
    config_path: &Path,
    root: &Path,
) -> Result<VersionCheckReport> {
    let inputs = Inputs::new(config_path, &args.dir).with_surface(cli::operator_surface());
    let report = versions::report(root, config, &inputs)?;
    Ok(VersionCheckReport {
        skip: report.skip,
        rows: report.rows,
        notices: report.notices,
    })
}

/// Every `pins` entry, then every template, at the versions the manifests
/// contain: the files `check` compares. Both are planned before either is
/// written. A pin that does not match, a template that fails, or a file both
/// claim therefore leaves every file unchanged.
pub(crate) fn render_report(args: &RenderArgs) -> Result<RenderReport> {
    let config_path = config::resolve(args.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let root = &config::root_of(&config_path);
    let versions = pins::current_versions(root, &config)?;
    let served = versions_for_templates(root, &config, &[])?;
    let mut files = pins::plan(root, &config.pins, &versions)?;
    files.extend(templates::plan(
        root,
        &config.templates,
        &config.pins,
        &served,
        Some(&cli::operator_surface()),
    )?);
    if !args.dry_run() {
        pins::write(root, &config.pins, &versions)?;
        templates::write(
            root,
            &config.templates,
            &config.pins,
            &served,
            Some(&cli::operator_surface()),
        )?;
    }
    Ok(RenderReport {
        files: display_paths(files),
    })
}

pub(crate) fn ci_report(args: &CiArgs) -> Result<CiReport> {
    let config_path = config::resolve(args.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let planned = ci::plan(&config)?;
    if let Some(path) = &args.github_output {
        ci::write_github_output(&planned, path)?;
    }
    Ok(CiReport { plan: planned })
}
