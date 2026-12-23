use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result, ensure};
use ctl_core::formatdoc;
use semver::Version;
use verctl::changelog::{self, Dependency};
use verctl::cli::BumpArgs;
use verctl::config::{self, Config};
use verctl::prepare::{Overrides, VersionAction};
use verctl::release::SectionOptions;
use verctl::steps::{self, StepPlan, StepPlanPackage, StepTarget, WritePolicy};
use verctl::{Writes, forge, fragment, git, github, pins, prepare, release, templates};

use crate::presentation::{AutoMergeOutcome, BumpReport, VersionBump};

/// The versions templates render from.
///
/// A pin moves only what this release names. A template renders a whole file,
/// so a served file must also show the current version of each package that
/// no fragment bumped. That map costs a read of every manifest, so a repo that
/// serves nothing from a template never builds it.
pub(super) fn versions_for_templates(
    root: &Path,
    config: &Config,
    planned: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    if templates::any(root, &config.templates)? {
        return Ok(release::served_versions(root, config, planned));
    }
    Ok(planned.to_vec())
}

/// The token and Version PR that `bump --pr` writes with, settled before
/// anything is written; `None` when the run opens no pull request.
fn version_pr_target(
    args: &BumpArgs,
    config: &Config,
    root: &Path,
) -> Result<Option<(String, release::VersionPr)>> {
    if !args.open_pr() || args.dry_run() {
        return Ok(None);
    }
    let token = release::resolve_token()?;
    let version_pr = release::VersionPr::new(&config.proposal, root)?;
    Ok(Some((token, version_pr)))
}

fn empty_bump_report(
    args: &BumpArgs,
    config: &Config,
    root: &Path,
    mode: Writes,
) -> Result<BumpReport> {
    let closed_pr = if args.open_pr()
        && !mode.is_dry_run()
        && let Some(token) = release::try_env_token()?
        && forge::repo(root).is_ok()
        && let Ok(version_pr) = release::VersionPr::new(&config.proposal, root)
    {
        release::close_stale_pr_for(root, &token, &version_pr, config)?.map(|closed| closed.url)
    } else {
        None
    };
    Ok(BumpReport {
        bumps: Vec::new(),
        changelog: String::new(),
        consume: Vec::new(),
        pins: Vec::new(),
        pr: (args.open_pr() && closed_pr.is_none()).then(|| "no-op".to_owned()),
        auto_merge: None,
        closed_pr,
        after: Vec::new(),
        dry_run: mode.is_dry_run(),
        notices: Vec::new(),
    })
}

fn resolve_auto_merge_plan(
    args: &BumpArgs,
    target: Option<&(String, release::VersionPr)>,
    root: &Path,
    plan: &[prepare::PlanEntry],
) -> Result<release::AutoMergePlan> {
    match target {
        Some((token, version_pr)) if args.auto_merge_prerelease() => {
            release::plan_prerelease_auto_merge(root, token, &version_pr.base, plan)
        }
        Some(_) if !release::is_prerelease_only(plan) => {
            Ok(release::AutoMergePlan::disable_if_enabled())
        }
        Some(_) | None => Ok(release::AutoMergePlan::leave()),
    }
}

fn validate_bump_args(args: &BumpArgs) -> Result<()> {
    ensure!(
        args.prerelease.is_none() || !args.promote,
        "--prerelease and --promote cannot be used together"
    );
    ensure!(
        !args.auto_merge_prerelease() || args.open_pr(),
        "--auto-merge-prerelease requires --pr"
    );
    Ok(())
}

fn bump_overrides(args: &BumpArgs, config: &Config) -> Result<Overrides> {
    let action = args
        .prerelease
        .clone()
        .map(VersionAction::Prerelease)
        .or_else(|| args.promote.then_some(VersionAction::Promote));
    Overrides::for_action(config, action, &args.packages)
}

pub(crate) fn bump_report(args: &BumpArgs) -> Result<BumpReport> {
    validate_bump_args(args)?;
    let dry_run = args.dry_run();
    let mode = args.writes();
    let config_path = config::resolve(args.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let overrides = bump_overrides(args, &config)?;
    let fragments = fragment::load_dir(&args.dir)?;
    let root = &config::root_of(&config_path);
    let (plan, dep_rewrites) = prepare::plan_with_overrides(&config, &fragments, root, &overrides)?;
    let dep_entries = prepare::changelog_dependencies(&dep_rewrites);
    if plan.is_empty() && release::contributing_fragments(&plan, &fragments).is_empty() {
        return empty_bump_report(args, &config, root, mode);
    }
    let recovered = release::recovered_fragments(root, &args.dir, &plan, &fragments)?;
    let target = version_pr_target(args, &config, root)?;
    let token = target.as_ref().map(|(token, _)| token.as_str());
    let bumps = plan_bumps(&plan);
    let planned = plan_pairs(&plan);
    let served = versions_for_templates(root, &config, &planned)?;
    // Before a manifest moves: a stale pin must not leave
    // versions bumped with no changelog, no follow-up, and fragments
    // still on disk.
    let mut pinned = pins::plan(root, &config.pins, &planned)?;
    pinned.extend(templates::plan(
        root,
        &config.templates,
        &config.pins,
        &served,
    )?);
    let cwd = env::current_dir()
        .and_then(|dir| dir.canonicalize())
        .context("the working directory")?;
    let steps = prepare::steps_for_config(&config, &plan, &cwd);
    let declared_commands = declared_version_commands(&config, &plan)?;
    let note_assets = ReleaseNoteAssets::load(&config, root, &args.dir, &plan)?;
    if dry_run {
        let mut after = step_commands(&steps);
        after.extend(declared_commands);
        let preview = Preview {
            bumps,
            pinned,
            after,
            open_pr: args.open_pr(),
            options: note_assets.section_options(),
        };
        return preview_report(root, &plan, &fragments, &recovered, &dep_entries, preview);
    }
    let auto_merge_plan = resolve_auto_merge_plan(args, target.as_ref(), root, &plan)?;
    let origins = release::origins_with(root, token, &config.changelog, &fragments, &recovered)?;
    let shown = shown_fragments(&recovered, &fragments);
    let section_options = note_assets.section_options();
    let rendered =
        release::render_release_notes(&plan, &shown, &origins, &dep_entries, &section_options)?;
    let consumed = release::contributing_fragments(&plan, &fragments);
    let applied = apply_version_writes(VersionWriteInput {
        config: &config,
        root,
        plan: &plan,
        planned: &planned,
        served: &served,
        shown: &shown,
        origins: &origins,
        dep_entries: &dep_entries,
        section_options: &section_options,
        header_path: note_assets.header_path.as_deref(),
        steps,
        declared_commands,
        consumed: &consumed,
    })?;
    release::consume_fragments(consumed)?;
    if let Some(header_path) = &note_assets.header_path {
        fs::remove_file(header_path)
            .with_context(|| format!("delete {}", header_path.display()))?;
    }
    let (pr, auto_merge) = open_version_pr(
        target.as_ref(),
        root,
        &rendered,
        &plan,
        &applied.paths,
        note_assets.proposal_template.as_deref(),
        auto_merge_plan.action,
    )?;
    Ok(BumpReport {
        changelog: rendered.changelog,
        consume: applied.consume,
        pins: display_paths(applied.pinned),
        pr,
        auto_merge,
        closed_pr: None,
        after: applied.after,
        dry_run: false,
        bumps,
        notices: auto_merge_plan.notice.into_iter().collect(),
    })
}

fn open_version_pr(
    target: Option<&(String, release::VersionPr)>,
    root: &Path,
    rendered: &release::RenderedRelease,
    plan: &[prepare::PlanEntry],
    paths: &[PathBuf],
    proposal_template: Option<&str>,
    auto_merge: release::PrAutoMerge,
) -> Result<(Option<String>, Option<AutoMergeOutcome>)> {
    let Some((token, version_pr)) = target else {
        return Ok((None, None));
    };
    let promoted = promoted_names(plan);
    let body = release::structured_pr_body(rendered, plan, &promoted, proposal_template)?;
    let Some(outcome) = release::open_or_update_pr_with_auto_merge(
        root, token, version_pr, paths, &body, auto_merge,
    )?
    else {
        return Ok((None, None));
    };
    let auto_merge_outcome = match outcome.auto_merge {
        release::AutoMergeChange::Enabled => Some(AutoMergeOutcome::Enabled),
        release::AutoMergeChange::Disabled => Some(AutoMergeOutcome::Disabled),
        release::AutoMergeChange::Unchanged => None,
    };
    Ok((Some(outcome.pr.url), auto_merge_outcome))
}

struct ReleaseNoteAssets {
    date: Option<String>,
    compare_urls: BTreeMap<String, String>,
    header_path: Option<PathBuf>,
    header_summary: Option<String>,
    changelog_template: Option<String>,
    proposal_template: Option<String>,
}

impl ReleaseNoteAssets {
    fn load(config: &Config, root: &Path, dir: &Path, plan: &[prepare::PlanEntry]) -> Result<Self> {
        let header = fragment::load_release_header(dir)?;
        let header_path = header
            .as_ref()
            .map(|_| dir.join(fragment::RELEASE_HEADER_FILE));
        let header_summary = header
            .map(|hdr| hdr.summary)
            .filter(|text| !text.trim().is_empty());
        let changelog_template =
            read_optional_template(root, config.changelog.template.as_deref())?;
        let proposal_template = read_optional_template(root, config.proposal.template.as_deref())?;
        let date = config.changelog.dates.then(changelog::utc_date_today);
        let compare_urls = release::compare_urls_for(config, root, plan);
        Ok(Self {
            date,
            compare_urls,
            header_path,
            header_summary,
            changelog_template,
            proposal_template,
        })
    }

    fn section_options(&self) -> SectionOptions<'_> {
        SectionOptions {
            date: self.date.as_deref(),
            compare_urls: &self.compare_urls,
            summary: self.header_summary.as_deref(),
            template: self.changelog_template.as_deref(),
        }
    }
}

fn read_optional_template(root: &Path, path: Option<&Path>) -> Result<Option<String>> {
    path.map(|rel| {
        let full = root.join(rel);
        fs::read_to_string(&full).with_context(|| format!("read template {}", full.display()))
    })
    .transpose()
}

fn promoted_names(plan: &[prepare::PlanEntry]) -> Vec<String> {
    plan.iter()
        .filter(|entry| {
            Version::parse(&entry.from).is_ok_and(|ver| !ver.pre.is_empty())
                && Version::parse(&entry.to).is_ok_and(|ver| ver.pre.is_empty())
        })
        .map(|entry| entry.name.clone())
        .collect()
}

struct VersionWriteInput<'a> {
    config: &'a Config,
    root: &'a Path,
    plan: &'a [prepare::PlanEntry],
    planned: &'a [(String, String)],
    served: &'a [(String, String)],
    shown: &'a [fragment::Fragment],
    origins: &'a release::FragmentOrigin,
    dep_entries: &'a BTreeMap<String, Vec<Dependency>>,
    section_options: &'a SectionOptions<'a>,
    header_path: Option<&'a Path>,
    steps: Vec<prepare::Step>,
    declared_commands: Vec<String>,
    consumed: &'a [&'a fragment::Fragment],
}

struct AppliedVersion {
    pinned: Vec<PathBuf>,
    paths: Vec<PathBuf>,
    consume: Vec<String>,
    after: Vec<String>,
}

/// Apply manifest bumps, dependent rewrites, `pins`, lockfiles, declared steps,
/// served templates, changelogs, and legacy hooks in order.
///
/// `pins` run before lockfile owners so `cargo update --workspace` sees updated
/// sibling pins in root `Cargo.toml`. They run again after declared `version`
/// steps so any step-rewritten file keeps the bumped version with no duplicate
/// entries in `pinned`.
fn apply_version_writes(input: VersionWriteInput<'_>) -> Result<AppliedVersion> {
    let VersionWriteInput {
        config,
        root,
        plan,
        planned,
        served,
        shown,
        origins,
        dep_entries,
        section_options,
        header_path,
        mut steps,
        declared_commands,
        consumed,
    } = input;
    prepare::apply_plan(plan)?;
    let extra_dependents = prepare::apply_unbumped_dependents(config, root, plan)?;
    let non_overridden_dependents: Vec<PathBuf> = extra_dependents
        .iter()
        .filter(|path| !is_lockfile_overridden(config, root, path))
        .cloned()
        .collect();
    prepare::append_owner_steps(&mut steps, &non_overridden_dependents);
    let (owner_steps, legacy_after): (Vec<prepare::Step>, Vec<prepare::Step>) =
        steps.into_iter().partition(|step| step.lockfile.is_some());
    let mut after = step_commands(&owner_steps);
    after.extend(declared_commands);
    after.extend(step_commands(&legacy_after));
    pins::write(root, &config.pins, planned)?;
    prepare::run_steps(&owner_steps)?;
    let step_written = run_declared_version_steps(config, root, plan, &extra_dependents)?;
    let mut pinned = pins::write(root, &config.pins, planned)?;
    pinned.extend(templates::write(
        root,
        &config.templates,
        &config.pins,
        served,
    )?);
    let changelogs = release::write_changelogs_with_options(
        config,
        root,
        plan,
        shown,
        origins,
        dep_entries,
        section_options,
    )?;
    prepare::run_steps(&legacy_after)?;
    let consume = file_names(consumed);
    let mut paths: Vec<PathBuf> = plan.iter().map(|entry| entry.path.clone()).collect();
    paths.extend(extra_dependents);
    paths.extend(pinned.iter().cloned());
    paths.extend(changelogs);
    paths.extend(consumed.iter().map(|fragment| fragment.path.clone()));
    if let Some(header) = header_path {
        paths.push(header.to_path_buf());
    }
    paths.extend(owner_steps.iter().filter_map(|step| step.lockfile.clone()));
    paths.extend(step_written);
    let ignored = if config.prepare.stage_ignored {
        git::IgnoredFiles::Include
    } else {
        git::IgnoredFiles::Skip
    };
    let staged = git::assert_only_allowed(root, &paths, &config.prepare.stage, ignored)?;
    paths.extend(staged);
    Ok(AppliedVersion {
        pinned,
        paths,
        consume,
        after,
    })
}

fn is_lockfile_overridden(config: &Config, root: &Path, manifest: &Path) -> bool {
    config
        .packages
        .iter()
        .any(|spec| root.join(&spec.path) == manifest && spec.lockfile_step(config).is_some())
}

fn push_step_command(config: &Config, step_name: &str, commands: &mut Vec<String>) -> Result<()> {
    let step = config
        .steps
        .get(step_name)
        .with_context(|| format!("missing step {step_name:?}"))?;
    commands.push(step.command());
    Ok(())
}

fn declared_version_commands(config: &Config, plan: &[prepare::PlanEntry]) -> Result<Vec<String>> {
    let mut commands = Vec::new();
    for entry in plan {
        let spec = config.find(&entry.name)?;
        if let Some(step_name) = spec.lockfile_step(config) {
            push_step_command(config, step_name, &mut commands)?;
        }
        for step_name in &spec.at.version {
            push_step_command(config, step_name, &mut commands)?;
        }
    }
    for step_name in &config.at.version {
        push_step_command(config, step_name, &mut commands)?;
    }
    Ok(commands)
}

/// Execute declared Lockfile steps (verifying parsed lockfile agreement) and
/// `version` steps (per-package then run-wide) before served files render.
fn run_declared_version_steps(
    config: &Config,
    root: &Path,
    plan: &[prepare::PlanEntry],
    extra_dependents: &[PathBuf],
) -> Result<Vec<PathBuf>> {
    let extra_lockfile_specs: Vec<_> = extra_dependents
        .iter()
        .filter_map(|manifest| {
            config
                .packages
                .iter()
                .find(|spec| root.join(&spec.path) == *manifest)
                .filter(|spec| spec.lockfile_step(config).is_some())
        })
        .collect();
    let has_any = !config.at.version.is_empty()
        || !extra_lockfile_specs.is_empty()
        || plan.iter().any(|entry| {
            config.find(&entry.name).is_ok_and(|spec| {
                spec.lockfile_step(config).is_some() || !spec.at.version.is_empty()
            })
        });
    if !has_any {
        return Ok(Vec::new());
    }
    let packages: Vec<StepPlanPackage> = plan
        .iter()
        .map(|entry| {
            let rel = entry
                .path
                .strip_prefix(root)
                .unwrap_or(&entry.path)
                .to_string_lossy()
                .replace('\\', "/");
            let mut item = StepPlanPackage::new(&entry.name, &entry.to, rel);
            item.previous_version = Some(entry.from.clone());
            item
        })
        .collect();
    let plan_file = steps::write_plan_file(&StepPlan::new(packages))?;
    let mut written = Vec::new();
    for entry in plan {
        let spec = config.find(&entry.name)?;
        let mut target = StepTarget::new(&entry.name, &entry.to);
        target.previous_version = Some(&entry.from);
        if let Some(step_name) = spec.lockfile_step(config) {
            written.extend(run_lockfile_step(
                config,
                root,
                step_name,
                plan_file.path(),
                &target,
                &entry.path,
            )?);
        }
        for step_name in &spec.at.version {
            written.extend(run_named_step(
                config,
                root,
                step_name,
                plan_file.path(),
                Some(&target),
            )?);
        }
    }
    for spec in extra_lockfile_specs {
        if let Some(step_name) = spec.lockfile_step(config) {
            let current = spec.current(config, root)?;
            let target = StepTarget::new(&spec.name, &current.version);
            written.extend(run_lockfile_step(
                config,
                root,
                step_name,
                plan_file.path(),
                &target,
                &current.path,
            )?);
        }
    }
    for step_name in &config.at.version {
        written.extend(run_named_step(
            config,
            root,
            step_name,
            plan_file.path(),
            None,
        )?);
    }
    Ok(written)
}

fn run_named_step(
    config: &Config,
    root: &Path,
    step_name: &str,
    plan_path: &Path,
    target: Option<&StepTarget<'_>>,
) -> Result<Vec<PathBuf>> {
    let step = config
        .steps
        .get(step_name)
        .with_context(|| format!("missing step {step_name:?}"))?;
    let changed = steps::run_step(
        root,
        step_name,
        step,
        plan_path,
        target,
        WritePolicy::Enforced,
    )?;
    Ok(changed.into_iter().map(|rel| root.join(rel)).collect())
}

fn run_lockfile_step(
    config: &Config,
    root: &Path,
    step_name: &str,
    plan_path: &Path,
    target: &StepTarget<'_>,
    manifest: &Path,
) -> Result<Vec<PathBuf>> {
    let step = config
        .steps
        .get(step_name)
        .with_context(|| format!("missing step {step_name:?}"))?;
    let changed = steps::run_step(
        root,
        step_name,
        step,
        plan_path,
        Some(target),
        WritePolicy::Enforced,
    )?;
    steps::verify_lockfile_step(
        root,
        step_name,
        step,
        target.package,
        manifest,
        target.version,
    )?;
    Ok(changed.into_iter().map(|rel| root.join(rel)).collect())
}

fn plan_bumps(plan: &[prepare::PlanEntry]) -> Vec<VersionBump> {
    plan.iter()
        .map(|entry| VersionBump {
            name: entry.name.clone(),
            from: entry.from.clone(),
            to: entry.to.clone(),
            bump: entry.bump.as_str().to_owned(),
        })
        .collect()
}

fn plan_pairs(plan: &[prepare::PlanEntry]) -> Vec<(String, String)> {
    plan.iter()
        .map(|entry| (entry.name.clone(), entry.to.clone()))
        .collect()
}

fn step_commands(steps: &[prepare::Step]) -> Vec<String> {
    steps.iter().map(prepare::Step::command).collect()
}

/// What a section renders from: the fragments earlier candidates consumed,
/// oldest first, then the pending ones. Only the pending ones are consumed.
fn shown_fragments(
    recovered: &[release::RecoveredFragment],
    pending: &[fragment::Fragment],
) -> Vec<fragment::Fragment> {
    recovered
        .iter()
        .map(|recovered| recovered.fragment.clone())
        .chain(pending.iter().cloned())
        .collect()
}

/// The file name of each consumed fragment, as the report lists it.
fn file_names(fragments: &[&fragment::Fragment]) -> Vec<String> {
    fragments
        .iter()
        .map(|fragment| {
            fragment
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("?")
                .to_owned()
        })
        .collect()
}

pub(super) fn display_paths(paths: Vec<PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .map(|path| path.display().to_string())
        .collect()
}

/// What `bump --dry-run` reports beside the changelog it renders.
struct Preview<'a> {
    bumps: Vec<VersionBump>,
    pinned: Vec<PathBuf>,
    after: Vec<String>,
    open_pr: bool,
    options: SectionOptions<'a>,
}

fn preview_report(
    root: &Path,
    plan: &[prepare::PlanEntry],
    fragments: &[fragment::Fragment],
    recovered: &[release::RecoveredFragment],
    dep_entries: &BTreeMap<String, Vec<Dependency>>,
    preview: Preview<'_>,
) -> Result<BumpReport> {
    let Preview {
        bumps,
        pinned,
        after,
        open_pr,
        options,
    } = preview;
    let origins = release::origins_with(
        root,
        None,
        &config::Changelog::default(),
        fragments,
        recovered,
    )?;
    let changelog = release::render_release_notes(
        plan,
        &shown_fragments(recovered, fragments),
        &origins,
        dep_entries,
        &options,
    )?
    .changelog;
    let consume = if open_pr {
        let refs: Vec<&fragment::Fragment> = fragments.iter().collect();
        file_names(&refs)
    } else {
        Vec::new()
    };
    let pr = open_pr.then(|| preview_pr(root));
    Ok(BumpReport {
        bumps,
        changelog,
        consume,
        pins: display_paths(pinned),
        pr,
        auto_merge: None,
        closed_pr: None,
        after,
        dry_run: true,
        notices: Vec::new(),
    })
}

/// What `version --pr` would do to the Version PR, found without writing
/// anything. The branch needs the base, and the lookup needs a token.
fn preview_pr(root: &Path) -> String {
    let Ok(base) = github::base_branch(root) else {
        return formatdoc!(
            "open or update {prefix}<base> (base not resolved)",
            prefix = release::VERSION_BRANCH_PREFIX
        );
    };
    let branch = release::version_branch(&base);
    let Ok(token) = release::resolve_token() else {
        return formatdoc!("open or update {branch} (auth not checked)");
    };
    match github::repo(root).and_then(|repo| github::existing_pr(&token, &repo, &branch)) {
        Ok(Some(existing)) => formatdoc!("update {url}", url = existing.url),
        Ok(None) => formatdoc!("open {branch}"),
        Err(_) => formatdoc!("open or update {branch} (lookup failed)"),
    }
}
