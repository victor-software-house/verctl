//! The `verctl` binary: parses the command line and runs the chosen command.

use std::env;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ctl_core::prelude::*;
use ctl_core::{formatdoc, shell};
use semver::Version;
use verctl::cli::{
    self, AssetArgs, BootstrapArgs, Check, CheckArgs, CiArgs, Cli, Command, PackslipArgs,
    ReleaseArgs, ReleaseOptions, ReleaseStep, RenderArgs, SemverArgs, StatusArgs,
    SubcommandOverrides, TrustArgs, VersionArgs,
};
use verctl::config::{self, Config};
use verctl::content::Inputs;
use verctl::fragment::{self, Bump};
use verctl::registry_token::{NewCrates, RegistryToken};
use verctl::{
    Writes, assets, bootstrap, ci, first_publish, forge, gate, git, github, lookup, packslip,
    pending, pins, prepare, publish, registry, registry_check, registry_token, release,
    semver_check, templates, trust, trust_check, versions,
};

mod presentation;

use presentation::{
    AssetsReport, CheckReport, CheckResult, CiReport, CratesReport, InstructionsReport,
    PackslipReport, PartialRow, ReleaseReport, ReleaseRow, RenderReport, Report, SemverReport,
    StatusAssets, StatusFragment, StatusPackage, StatusReport, Unchecked, VendoredReport,
    VersionBump, VersionCheckReport, VersionReport,
};

const INSTRUCTIONS: &str = include_str!("instructions.md");

fn main() -> ExitCode {
    App::<Cli>::new("verctl")
        .completion()
        .mounted_as("ver")
        .view(|cli| {
            if matches!(cli.command, Command::Completion(_)) {
                shell::view(cli.format.format)
            } else {
                cli.format.view(cli.color.color())
            }
        })
        .run(execute)
}

fn execute(cli: Cli) -> Result<Report> {
    require_version(env!("CARGO_PKG_VERSION"), cli.min_version.as_ref())?;
    match cli.command {
        Command::Instructions => Ok(Report::Instructions(InstructionsReport::new(INSTRUCTIONS))),
        Command::Status(args) => status_report(&args).map(Report::Status),
        Command::Check(args) => check_report(&args).map(Report::Check),
        Command::Version(args) => version_report(&args).map(Report::Version),
        Command::Release(args) => match &args.step {
            Some(ReleaseStep::Asset(asset)) => asset.vendored.as_ref().map_or_else(
                || asset_report(asset, &args).map(Report::Assets),
                |name| vendored_report(asset, &args, name).map(Report::Vendored),
            ),
            Some(ReleaseStep::Packslip(step)) => packslip_report(step, &args).map(Report::Packslip),
            Some(ReleaseStep::Bootstrap(step)) => {
                bootstrap_report(step, &args).map(Report::Release)
            }
            Some(ReleaseStep::Trust(step)) => trust_report(step, &args).map(Report::Crates),
            None => release_report(&args).map(Report::Release),
        },
        Command::Render(args) => render_report(&args).map(Report::Render),
        Command::Ci(args) => ci_report(&args).map(Report::Ci),
        Command::Semver(args) => semver_report(&args).map(Report::Semver),
        Command::Completion(command) => Ok(Report::Script(command.script("verctl")?)),
    }
}

/// Fails when `own`, this verctl's version, is older than `minimum` in semver
/// order, where a candidate orders below its stable release. Without a
/// minimum, any version passes.
fn require_version(own: &str, minimum: Option<&Version>) -> Result<()> {
    let Some(minimum) = minimum else {
        return Ok(());
    };
    let parsed = Version::parse(own).with_context(|| format!("verctl's own version {own}"))?;
    if parsed < *minimum {
        bail!(
            "verctl {own} is older than {minimum}, the minimum this release workflow needs: move the verctl pin and the workflow ref together"
        );
    }
    Ok(())
}

fn semver_report(args: &SemverArgs) -> Result<SemverReport> {
    let config = forge::load_config(&args.config)?;
    let fragments = fragment::load_dir(&args.dir)?;
    Ok(SemverReport {
        crates: semver_check::run(&config, &config::root_of(&args.config), &fragments)?,
    })
}

/// Each check [`CheckArgs::selected`] names, in order. A check that cannot
/// finish fails the run with its own error, and the checks after it do not
/// run.
fn check_report(args: &CheckArgs) -> Result<CheckReport> {
    let config = forge::load_config(&args.config)?;
    let root = &config::root_of(&args.config);
    let checks = args
        .selected()
        .into_iter()
        .map(|check| match check {
            Check::Fragments => check_fragments(args, &config, root),
            Check::Served => check_served(root, &config).map(|()| CheckResult::Served),
            Check::Versions => check_versions(args, &config, root).map(CheckResult::Versions),
            Check::Registry => check_registry(args, &config, root).map(CheckResult::Registry),
            Check::Trust => trust_check::check(
                &config,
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
    root: &Path,
) -> Result<registry_check::Report> {
    let settings = gate::Settings::new(
        &args.crates_io_index,
        Duration::from_secs(args.release_wait),
    );
    registry_check::registry_with_gate(config, &args.config, root, &args.crates_io_api, &settings)
}

/// Fragments that parse and that `version` would accept. Every package they
/// name is declared, and no bump in them is refused.
fn check_fragments(args: &CheckArgs, config: &Config, root: &Path) -> Result<CheckResult> {
    let fragments = fragment::load_dir(&args.dir)?;
    if !fragments.is_empty() {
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
    bail!(
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
        "{count} served file(s) differ from the versions on HEAD; run `verctl render` to write them:\n{list}",
        count = problems.len(),
        list = problems.join("\n"),
    );
}

/// Each declared manifest version against the merge-base of HEAD and the
/// default branch.
fn check_versions(args: &CheckArgs, config: &Config, root: &Path) -> Result<VersionCheckReport> {
    let inputs = Inputs::new(&args.config, &args.dir).with_surface(cli::operator_surface());
    let report = versions::report(root, config, &inputs)?;
    Ok(VersionCheckReport {
        skip: report.skip,
        rows: report.rows,
        notices: report.notices,
    })
}

/// The versions templates render from.
///
/// A pin moves only what this release names. A template renders a whole file,
/// so a served file must also show the current version of each package that
/// no fragment bumped. That map costs a read of every manifest, so a repo that
/// serves nothing from a template never builds it.
fn versions_for_templates(
    root: &Path,
    config: &Config,
    planned: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    if templates::any(root, &config.templates)? {
        return Ok(release::served_versions(root, config, planned));
    }
    Ok(planned.to_vec())
}

/// The token and Version PR that `version --pr` writes with, settled before
/// anything is written; `None` when the run opens no pull request.
fn version_pr_target(
    args: &VersionArgs,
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

fn empty_version_report(
    args: &VersionArgs,
    config: &config::Config,
    root: &Path,
    mode: Writes,
) -> Result<VersionReport> {
    let closed_pr = if args.open_pr()
        && !mode.is_dry_run()
        && let Some(token) = release::env_token()
        && forge::repo(root).is_ok()
        && let Ok(version_pr) = release::VersionPr::new(&config.proposal, root)
    {
        release::close_stale_pr(root, &token, &version_pr)?.map(|closed| closed.url)
    } else {
        None
    };
    Ok(VersionReport {
        bumps: Vec::new(),
        changelog: String::new(),
        consume: Vec::new(),
        pins: Vec::new(),
        pr: (args.open_pr() && closed_pr.is_none()).then(|| "no-op".to_owned()),
        closed_pr,
        after: Vec::new(),
        dry_run: mode.is_dry_run(),
    })
}

fn version_report(args: &VersionArgs) -> Result<VersionReport> {
    let dry_run = args.dry_run();
    let mode = if dry_run {
        Writes::DryRun
    } else {
        Writes::Apply
    };
    let config = forge::load_config(&args.config)?;
    let fragments = fragment::load_dir(&args.dir)?;
    let root = &config::root_of(&args.config);
    let plan = prepare::plan(&config, &fragments, root)?;
    if plan.is_empty() && release::contributing_fragments(&plan, &fragments).is_empty() {
        return empty_version_report(args, &config, root, mode);
    }
    let recovered = release::recovered_fragments(root, &args.dir, &plan, &fragments)?;
    let target = version_pr_target(args, &config, root)?;
    let token = target.as_ref().map(|(token, _)| token.as_str());
    let bumps: Vec<VersionBump> = plan
        .iter()
        .map(|entry| VersionBump {
            name: entry.name.clone(),
            from: entry.from.clone(),
            to: entry.to.clone(),
            bump: entry.bump.as_str().to_owned(),
        })
        .collect();
    let planned: Vec<(String, String)> = plan
        .iter()
        .map(|entry| (entry.name.clone(), entry.to.clone()))
        .collect();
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
        Some(&cli::operator_surface()),
    )?);
    let cwd = env::current_dir()
        .and_then(|dir| dir.canonicalize())
        .context("the working directory")?;
    let steps = prepare::steps(&plan, config.prepare.after.as_deref(), &cwd);
    let after: Vec<String> = steps.iter().map(prepare::Step::command).collect();
    if dry_run {
        let preview = Preview {
            bumps,
            pinned,
            after,
            open_pr: args.open_pr(),
        };
        return preview_report(root, &plan, &fragments, &recovered, preview);
    }
    let origins = release::origins_with(root, token, &config.changelog, &fragments, &recovered)?;
    let shown = shown_fragments(&recovered, &fragments);
    let changelog = release::changelog_sections_with(&plan, &shown, &origins)?;
    prepare::apply_plan(&plan)?;
    // The tag names the merge commit, so a pin that lands after publish
    // never reaches the tree consumers fetch by ref. Rewrite them here,
    // where they ride the Version PR. Only the versions this release
    // names: a pin on a package no fragment bumped stays where it is.
    let mut pinned = pins::write(root, &config.pins, &planned)?;
    // Served files are rendered from the templates beside them, on the same
    // commit, and staged from here: a repo never lists them in stage.
    pinned.extend(templates::write(
        root,
        &config.templates,
        &config.pins,
        &served,
        Some(&cli::operator_surface()),
    )?);
    let consumed = release::contributing_fragments(&plan, &fragments);
    let changelogs = release::write_changelogs_with(&config, root, &plan, &shown, &origins)?;
    prepare::run_steps(&steps)?;
    let consume = file_names(&consumed);
    let mut paths: Vec<PathBuf> = plan.iter().map(|entry| entry.path.clone()).collect();
    paths.extend(pinned.iter().cloned());
    paths.extend(changelogs);
    paths.extend(consumed.iter().map(|fragment| fragment.path.clone()));
    paths.extend(steps.iter().filter_map(|step| step.lockfile.clone()));
    let ignored = if config.prepare.stage_ignored {
        git::IgnoredFiles::Include
    } else {
        git::IgnoredFiles::Skip
    };
    let staged = git::assert_only_allowed(root, &paths, &config.prepare.stage, ignored)?;
    paths.extend(staged);
    release::consume_fragments(consumed)?;
    let mut pr = None;
    if let Some((token, version_pr)) = &target {
        let opened = release::open_or_update_pr(root, token, version_pr, &paths, &changelog)?;
        pr = opened.map(|opened| opened.url);
    }
    Ok(VersionReport {
        changelog,
        consume,
        pins: display_paths(pinned),
        pr,
        closed_pr: None,
        after,
        dry_run: false,
        bumps,
    })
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

fn display_paths(paths: Vec<PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .map(|path| path.display().to_string())
        .collect()
}

/// What `version --dry-run` reports beside the changelog it renders.
struct Preview {
    bumps: Vec<VersionBump>,
    pinned: Vec<PathBuf>,
    after: Vec<String>,
    open_pr: bool,
}

fn preview_report(
    root: &Path,
    plan: &[prepare::PlanEntry],
    fragments: &[fragment::Fragment],
    recovered: &[release::RecoveredFragment],
    preview: Preview,
) -> Result<VersionReport> {
    let Preview {
        bumps,
        pinned,
        after,
        open_pr,
    } = preview;
    let origins = release::origins_with(
        root,
        None,
        &config::Changelog::default(),
        fragments,
        recovered,
    )?;
    let changelog =
        release::changelog_sections_with(plan, &shown_fragments(recovered, fragments), &origins)?;
    let consume = if open_pr {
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
    } else {
        Vec::new()
    };
    let pr = open_pr.then(|| preview_pr(root));
    Ok(VersionReport {
        bumps,
        changelog,
        consume,
        pins: display_paths(pinned),
        pr,
        closed_pr: None,
        after,
        dry_run: true,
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

/// The registry token of a run that may create crates, and the notice a dry
/// run gives when `VERCTL_REGISTRY_TOKEN` is unset. A dry run uploads nothing,
/// so it needs no registry token.
fn require_new_token(options: &ReleaseOptions) -> Result<(Option<RegistryToken>, Option<String>)> {
    match RegistryToken::from_env_new(&options.registry_token_env) {
        Ok(token) => Ok((Some(token), None)),
        Err(error) if options.dry_run() => {
            Ok((None, Some(format!("a real run would fail: {error:#}"))))
        }
        Err(error) => Err(error),
    }
}

/// Like [`require_new_token`], but leaves a missing token on a real run to the
/// caller, which names every token it lacks.
fn optional_new_token(options: &ReleaseOptions) -> (Option<RegistryToken>, Option<String>) {
    match RegistryToken::from_env_new(&options.registry_token_env) {
        Ok(token) => (Some(token), None),
        Err(error) if options.dry_run() => {
            (None, Some(format!("a real run would fail: {error:#}")))
        }
        Err(_) => (None, None),
    }
}

/// What a release leaves out, declares and starts, from its options.
fn scope_of(options: &ReleaseOptions, new_crates: NewCrates) -> publish::Scope {
    publish::Scope {
        skip_assets: options.skip_assets,
        declared_assets: options.declared_assets.clone(),
        releases_only: options.releases_only,
        assets_dir: options.assets_dir.clone(),
        new_crates,
        stage_missing: options.stage_missing,
    }
}

/// The proofs a release may go past, from its options.
const fn allow_of(options: &ReleaseOptions) -> publish::Allow {
    publish::Allow {
        workflow_change: options.allow.allow_workflow_change,
        off_default_branch: options.allow.allow_off_default_branch,
    }
}

/// The crates.io the release reads, and the owner's token for its entries.
fn crates_io_of<'a>(
    options: &'a ReleaseOptions,
    owner_token: Option<&'a str>,
) -> registry::CratesIo<'a> {
    registry::CratesIo {
        index: &options.crates_io_index,
        api: &options.crates_io_api,
        owner_token,
    }
}

fn release_report(args: &ReleaseArgs) -> Result<ReleaseReport> {
    if args.new_crates && args.stage_missing {
        bail!("--new and --stage-missing cannot be used together");
    }
    let (registry_token, token_notice) = if args.new_crates {
        require_new_token(args)?
    } else {
        (RegistryToken::from_env(&args.registry_token_env)?, None)
    };
    let config = forge::load_config(&args.config)?;
    let root = &config::root_of(&args.config);
    let new_crates = if args.new_crates {
        NewCrates::Every
    } else {
        NewCrates::Off
    };
    let mode = if args.dry_run() {
        Writes::DryRun
    } else {
        Writes::Apply
    };
    let owner_token = registry_token::owner_token();
    let run = publish::run_pending(
        &config,
        &args.config,
        root,
        mode,
        &scope_of(args, new_crates),
        allow_of(args),
        registry_token.as_ref(),
        crates_io_of(args, owner_token.as_deref()),
    )?;
    if let Some(path) = &args.github_output {
        let staged = matches!(run.outcome, publish::Outcome::AwaitingBootstrap);
        github::write_output(path, &format!("staged={staged}\n"))?;
    }
    if !mode.is_dry_run() {
        write_release_summary(&run)?;
    }
    Ok(release_report_of(run, mode, token_notice, Vec::new()))
}

/// Append a concise Markdown summary to `$GITHUB_STEP_SUMMARY` when running
/// inside GitHub Actions.
fn write_release_summary(run: &publish::Run) -> Result<()> {
    let Some(path) = env::var_os("GITHUB_STEP_SUMMARY").filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    let Some(body) = release_summary_markdown(run) else {
        return Ok(());
    };
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open GITHUB_STEP_SUMMARY {}", Path::new(&path).display()))?;
    file.write_all(body.as_bytes())
        .context("write GITHUB_STEP_SUMMARY")
}

/// Markdown summary for GitHub Actions job summary pages, or `None` when
/// nothing was staged or released.
fn release_summary_markdown(run: &publish::Run) -> Option<String> {
    match run.outcome {
        publish::Outcome::NothingToRelease => None,
        publish::Outcome::AwaitingBootstrap => {
            let mut drafts = String::new();
            for url in &run.published.releases {
                let _ = writeln!(drafts, "- Draft Release: {url}");
            }
            let mut rows = String::new();
            for name in &run.awaiting_bootstrap {
                let _ = writeln!(rows, "| `{name}` | missing from crates.io |");
            }
            Some(formatdoc! {"
                ### Release staged — awaiting first-publish bootstrap

                Mutable draft Release staged at HEAD with all built assets; no crates published and no tag created.

                {drafts}
                | Crate | Status |
                |:--|:--|
                {rows}
                Run locally on the default branch to create the missing crates, register OIDC trusted publishing, and publish the staged draft:

                ```sh
                verctl release bootstrap
                ```
            "})
        }
        publish::Outcome::Released => {
            if run.published.packages.is_empty() && run.published.releases.is_empty() {
                return None;
            }
            let count = run.published.packages.len();
            let mut rows = String::new();
            for package in &run.published.packages {
                let note = package.note.as_deref().unwrap_or("");
                let _ = writeln!(
                    rows,
                    "| `{}` | `{}` | {} | {} |",
                    package.name, package.version, package.via, note
                );
            }
            let mut releases = String::new();
            for url in &run.published.releases {
                let _ = writeln!(releases, "- Release: {url}");
            }
            Some(formatdoc! {"
                <details>
                <summary>verctl published {count} package(s)</summary>

                | Package | Version | Via | Note |
                |:--|:--|:--|:--|
                {rows}
                {releases}
                </details>
            "})
        }
    }
}

/// The report of a release that `run` made, with the notice a dry run gave
/// for a missing token, and the trusted publisher rows that followed it.
fn release_report_of(
    run: publish::Run,
    mode: Writes,
    token_notice: Option<String>,
    trust: Vec<first_publish::Row>,
) -> ReleaseReport {
    let notices: Vec<String> = token_notice
        .into_iter()
        .chain(run.shortfalls.iter().map(ToString::to_string))
        .chain(run.warnings)
        .collect();
    ReleaseReport {
        outcome: run.outcome,
        packages: run.published.packages,
        releases: run.published.releases,
        allowed: run.allowed,
        dry_run: mode.is_dry_run(),
        notices,
        proof: run.proof,
        trust,
        awaiting_bootstrap: run.awaiting_bootstrap,
    }
}

/// `release bootstrap`: `release --new` for the crates named, or every crate
/// crates.io lacks, then `release trust` for each crate that release created.
/// A real run needs `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN`, checked
/// before any write. `--dry-run` needs neither.
fn bootstrap_report(step: &BootstrapArgs, before: &ReleaseArgs) -> Result<ReleaseReport> {
    let after = SubcommandOverrides::read(&env::args_os().collect::<Vec<_>>())?;
    let options = step.options.clone().under(&before.options, &after);
    let (registry_token, token_notice) = optional_new_token(&options);
    let config = forge::load_config(&options.config)?;
    let root = &config::root_of(&options.config);
    let owner_token = registry_token::owner_token();
    let request = bootstrap::Request {
        names: &step.crates,
        dry_run: options.dry_run(),
        scope: scope_of(&options, NewCrates::Off),
        allow: allow_of(&options),
        registry_token: registry_token.as_ref(),
        crates_io: crates_io_of(&options, owner_token.as_deref()),
    };
    let mode = if options.dry_run() {
        Writes::DryRun
    } else {
        Writes::Apply
    };
    let (run, trust) = bootstrap::run(&config, &options.config, root, &request)?;
    Ok(release_report_of(run, mode, token_notice, trust))
}

/// `release trust`: add this repository's trusted publisher entry to each
/// crate that lacks one. It needs `VERCTL_OWNER_TOKEN`, dry run included,
/// because the list of entries needs it.
fn trust_report(args: &TrustArgs, release: &ReleaseArgs) -> Result<CratesReport> {
    let path = args.config_under(release);
    let config = forge::load_config(path)?;
    let root = &config::root_of(path);
    let owner_token = registry_token::owner_token();
    let crates_io = registry::CratesIo {
        index: registry::CRATES_IO_INDEX,
        api: &args.crates_io_api,
        owner_token: owner_token.as_deref(),
    };
    let mode = if args.dry_run_under(release) {
        Writes::DryRun
    } else {
        Writes::Apply
    };
    let request = trust::Request::new(&args.crates, mode, crates_io);
    Ok(CratesReport {
        crates: trust::run(&config, root, &request)?,
    })
}

/// Every `pins` entry, then every template, at the versions the manifests
/// contain: the files `check` compares. Both are planned before either is
/// written. A pin that does not match, a template that fails, or a file both
/// claim therefore leaves every file unchanged.
fn render_report(args: &RenderArgs) -> Result<RenderReport> {
    let config = forge::load_config(&args.config)?;
    let root = &config::root_of(&args.config);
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

/// `release asset <target>`: build the target's tarball and upload nothing,
/// so the leg needs no token. `release --assets-dir` uploads it to the draft
/// after the run reads GitHub, and before any registry upload.
/// `--config` counts before or after `asset`.
fn asset_report(args: &AssetArgs, release: &ReleaseArgs) -> Result<AssetsReport> {
    let path = args.config_under(release);
    let config = forge::load_config(path)?;
    let root = &config::root_of(path);
    let planned = assets::plan(&config, root)?;
    let own = if args.prebuilt_self {
        Some(assets::own_build(&planned)?)
    } else {
        None
    };
    let prebuilt =
        assets::prebuilt_for(&planned, &args.target, own.as_deref(), assets::BUILD_TARGET)?;
    let tarball = assets::build(&planned, &args.target, root, prebuilt)?;
    Ok(AssetsReport {
        plan: planned,
        tarball: Some(tarball.display().to_string()),
        prebuilt: prebuilt.map(|path| path.display().to_string()),
    })
}

/// `release packslip`: sign the packslip of the Release the config declares,
/// keyless, or with the key in `VERCTL_PACKSLIP_KEY` and no transparency-log
/// entry. The manifest and the mode a flag or its variable gives win over the
/// config's, as every option does. The config is the one named before
/// `packslip`.
fn packslip_report(args: &PackslipArgs, release: &ReleaseArgs) -> Result<PackslipReport> {
    if release.dry_run() {
        bail!("release packslip signs for real and takes no --dry-run");
    }
    let config = forge::load_config(&release.config)?;
    let root = &config::root_of(&release.config);
    let declared = config
        .packslip
        .as_ref()
        .context("the config sets no `packslip`: there is no packslip to sign")?;
    let planned = assets::plan(&config, root)?;
    let tarballs = packslip::declared(&config, &planned);
    let context = packslip::Context::from_env(root, declared.pubkey.as_deref())?;
    let from_config = declared.manifest.as_ref().map(|path| root.join(path));
    let request = packslip::Request {
        manifest: args.manifest.as_deref().or(from_config.as_deref()),
        bin: &planned.bin,
        tarballs: &tarballs,
        tag: &args.tag,
        version: &args.release_version,
        commit: &args.commit,
        attest: args.attest.unwrap_or(declared.attest),
        assets_dir: &args.assets_dir,
    };
    Ok(PackslipReport {
        signed: packslip::run(&request, &context)?,
    })
}

/// `release asset <target> --vendored <name>`: build the set's archive for
/// the target, then upload it with its checksum unless `--dry-run`.
fn vendored_report(args: &AssetArgs, release: &ReleaseArgs, name: &str) -> Result<VendoredReport> {
    let path = args.config_under(release);
    let config = forge::load_config(path)?;
    let root = &config::root_of(path);
    let planned = assets::plan_vendored(&config, name)?;
    let archive = assets::build_vendored(&planned, &args.target, root)?;
    let uploaded = if args.dry_run_under(release) {
        None
    } else {
        Some(assets::upload_vendored(&planned, root, &archive)?)
    };
    Ok(VendoredReport {
        plan: planned,
        archive: Some(archive.display().to_string()),
        uploaded,
    })
}

fn ci_report(args: &CiArgs) -> Result<CiReport> {
    let config = forge::load_config(&args.config)?;
    let planned = ci::plan(&config)?;
    if let Some(path) = &args.github_output {
        ci::write_github_output(&planned, path)?;
    }
    Ok(CiReport { plan: planned })
}

/// The fragments, the asset plan, and the incomplete releases at HEAD.
///
/// With `--github-output`, `status` fetches the full history and needs a
/// token, so the workflow's plan is never partial. It writes the asset
/// outputs (`has_assets`, `tag`, `matrix`) and the release outputs
/// (`commits`, `pending`, `assets`).
///
/// Under `--vendored`, `status` plans the set and nothing else: it writes only
/// the asset outputs, and fetches no history, reads no token, and looks up no
/// release.
///
/// A config with no packages has no package assets to plan.
///
/// Without it, `status` changes nothing in the clone and reads the history
/// already there. With no token, or when a lookup cannot run
/// ([`lookup::Unavailable`]), it lists the incomplete releases as not checked,
/// with the reason. It never lists them as none.
///
/// `status` also names the enforcement level of the default branch's rules
/// ([`gate::Enforcement`]). Reading it never fails `status`: a missing token
/// or a refused read shows the level as unknown, with the reason.
///
/// Any other error, such as a release tag on the wrong commit, fails
/// `status` in both modes. Under `--github-output`, a lookup that cannot run
/// fails it too, since the workflow must not plan from a guess.
fn status_report(args: &StatusArgs) -> Result<StatusReport> {
    let fragments = fragment::load_dir(&args.dir)?;
    let config = forge::load_config(&args.config)?;
    let root = &config::root_of(&args.config);
    let assets = if let Some(name) = &args.vendored {
        let planned = assets::plan_vendored(&config, name)?;
        if let Some(path) = &args.github_output {
            assets::write_vendored_github_output(&planned, path)?;
        }
        Some(StatusAssets::Vendored(planned))
    } else if config.packages.is_empty() {
        None
    } else {
        let planned = assets::plan(&config, root)?;
        if let Some(path) = &args.github_output {
            assets::write_github_output(&planned, path)?;
        }
        planned
            .has_assets
            .then_some(StatusAssets::Packages(planned))
    };
    let Unreleased {
        rows: unreleased,
        unchecked: unreleased_unchecked,
        partial,
        notices,
    } = if args.vendored.is_some() {
        Unreleased::unchecked(Unchecked::vendored())
    } else {
        unreleased_state(args, &config, root)?
    };
    if args.vendored.is_none()
        && let Some(path) = &args.github_output
    {
        write_verctl_version(path)?;
    }
    let enforcement = if args.vendored.is_some() {
        gate::Enforcement::Unknown {
            reason: "a vendored plan reads no rules".to_owned(),
        }
    } else {
        gate::Enforcement::read(root)
    };
    let overall = fragments
        .iter()
        .map(fragment::Fragment::max_bump)
        .max()
        .unwrap_or(Bump::None);
    Ok(StatusReport {
        pending: fragments.len(),
        max: overall.as_str().to_owned(),
        fragments: fragments
            .iter()
            .map(|fragment| StatusFragment {
                file: fragment
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("?")
                    .to_owned(),
                max: fragment.max_bump().as_str().to_owned(),
                packages: fragment
                    .packages
                    .iter()
                    .map(|package| StatusPackage {
                        name: package.name.clone(),
                        bump: package.bump.as_str().to_owned(),
                    })
                    .collect(),
            })
            .collect(),
        assets,
        unreleased,
        unreleased_unchecked,
        partial,
        enforcement,
        notices,
    })
}

/// Appends `verctl-version`, this verctl's version, to `path` for the
/// release workflow's later jobs.
fn write_verctl_version(path: &Path) -> Result<()> {
    github::write_output(
        path,
        &format!("verctl-version={}\n", env!("CARGO_PKG_VERSION")),
    )
}

/// What `status` found about the releases HEAD still has to make.
struct Unreleased {
    /// Every package whose release at HEAD is incomplete, or `None` when not
    /// checked.
    rows: Option<Vec<ReleaseRow>>,
    /// Why `rows` was not checked.
    unchecked: Option<Unchecked>,
    /// Every release some of whose uploads are live, or `None` when not
    /// checked.
    partial: Option<Vec<PartialRow>>,
    /// One warning per published, immutable Release that lacks declared
    /// assets.
    notices: Vec<String>,
}

impl Unreleased {
    fn unchecked(reason: Unchecked) -> Self {
        Self {
            rows: None,
            unchecked: Some(reason),
            partial: None,
            notices: Vec::new(),
        }
    }
}

/// The incomplete releases at HEAD, or why they were not checked.
fn unreleased_state(args: &StatusArgs, config: &Config, root: &Path) -> Result<Unreleased> {
    let token = match &args.github_output {
        Some(_) => {
            publish::full_history(root)?;
            Some(release::resolve_token()?)
        }
        None => release::env_token(),
    };
    let new_crates = if args.new_crates {
        NewCrates::Every
    } else {
        NewCrates::Off
    };
    let assets = if args.skip_assets {
        pending::Assets::Skip
    } else {
        pending::Assets::Include
    };
    Ok(match token {
        Some(token) => {
            match pending::pending(
                config,
                &args.config,
                root,
                &token,
                assets,
                &[],
                None,
                &args.crates_io_index,
                &new_crates,
                &github::ReleaseList::default(),
            ) {
                Ok(planned) => {
                    if let Some(path) = &args.github_output {
                        pending::write_github_output(&planned, path)?;
                    }
                    Unreleased {
                        rows: Some(unreleased_rows(&planned)),
                        unchecked: None,
                        partial: Some(partial_rows(&planned)),
                        notices: planned.shortfalls.iter().map(ToString::to_string).collect(),
                    }
                }
                Err(error) if args.github_output.is_none() && lookup::is_unavailable(&error) => {
                    Unreleased::unchecked(Unchecked::failed(&error))
                }
                Err(error) => return Err(error),
            }
        }
        None => Unreleased::unchecked(Unchecked::missing_token()),
    })
}

/// Every release some, but not all, of whose uploads are live.
fn partial_rows(planned: &pending::Plan) -> Vec<PartialRow> {
    planned
        .partials
        .iter()
        .map(|partial| PartialRow {
            tag: partial.tag.clone(),
            live: partial.live,
            total: partial.total,
            noun: partial.noun.clone(),
            stop: partial.stop.clone(),
        })
        .collect()
}

/// Every package whose release at HEAD is incomplete.
fn unreleased_rows(planned: &pending::Plan) -> Vec<ReleaseRow> {
    planned
        .commits
        .iter()
        .flat_map(|commit| {
            commit.packages.iter().map(|package| ReleaseRow {
                name: package.name.clone(),
                version: package.version.clone(),
                commit: commit.sha.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;
    use ctl_core::parser;
    use semver::Version;
    use verctl::cli::Cli;

    #[test]
    fn cli_debug_assert() {
        parser::verify::<Cli>();
        let _ = Cli::command();
    }

    /// A verctl at or past the minimum runs, and an older one fails naming
    /// both versions. A candidate orders below its stable release, and
    /// candidate numbers compare as numbers.
    #[test]
    fn min_version_orders_candidates_below_their_release() {
        let minimum = Version::parse("0.8.6-rc.14").unwrap();
        for own in ["0.8.6-rc.14", "0.8.6-rc.15", "0.8.6", "0.9.0"] {
            assert!(super::require_version(own, Some(&minimum)).is_ok(), "{own}");
        }
        for own in ["0.8.6-rc.13", "0.8.6-rc.9", "0.8.5"] {
            let error = super::require_version(own, Some(&minimum)).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "verctl {own} is older than 0.8.6-rc.14, the minimum this release workflow needs: move the verctl pin and the workflow ref together"
                )
            );
        }
        let stable = Version::parse("0.8.6").unwrap();
        assert!(super::require_version("0.8.6-rc.14", Some(&stable)).is_err());
        super::require_version("0.0.1", None).unwrap();
    }
}
