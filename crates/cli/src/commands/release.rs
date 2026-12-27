use std::env;

use anyhow::{Context, Result, bail};
use verctl::cli::{
    AssetArgs, BootstrapArgs, PackslipArgs, ReleaseArgs, ReleaseOptions, SubcommandOverrides,
    TrustArgs,
};
use verctl::packslip::{self, Context as PackslipContext};
use verctl::registry_token::{NewCrates, RegistryToken};
use verctl::trust::{self, Request as TrustRequest};
use verctl::{
    Writes, assets, bootstrap, config, first_publish, forge, github, publish, registry,
    registry_token,
};

use crate::presentation::{
    AssetsReport, CratesReport, PackslipReport, ReleaseReport, VendoredReport,
    write_release_summary,
};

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

pub(crate) fn release_report(args: &ReleaseArgs) -> Result<ReleaseReport> {
    if args.new_crates && args.stage_missing {
        bail!("--new and --stage-missing cannot be used together");
    }
    if args.new_crates {
        registry_token::refuse_ci_new_crates()?;
    }
    let (registry_token, token_notice) = if args.new_crates {
        require_new_token(args)?
    } else {
        (RegistryToken::from_env(&args.registry_token_env)?, None)
    };
    let config_path = config::resolve(args.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let root = &config::root_of(&config_path);
    if !args.releases_only && publish::has_crates_io_uploads(&config, root)? {
        registry_token::refuse_ci_static_crates_io_token(registry_token.as_ref())?;
    }
    if !args.new_crates && !args.releases_only && !args.allow_static_registry_token {
        registry_token::refuse_ci_unopted_static_token(registry_token.as_ref())?;
    }
    let new_crates = if args.new_crates { NewCrates::Every } else { NewCrates::Off };
    let mode = args.writes();
    let owner_token = registry_token::owner_token();
    let scope = scope_of(args, new_crates);
    let run = publish::run_pending()
        .config(&config)
        .config_path(&config_path)
        .root(root)
        .mode(mode)
        .scope(&scope)
        .allow(allow_of(args))
        .maybe_registry_token(registry_token.as_ref())
        .crates_io(crates_io_of(args, owner_token.as_deref()))
        .call()?;
    if let Some(path) = &args.github_output {
        let staged = matches!(run.outcome, publish::Outcome::AwaitingBootstrap);
        github::write_output(path, &format!("staged={staged}\n"))?;
    }
    if !mode.is_dry_run() {
        write_release_summary(&run)?;
    }
    Ok(release_report_of(run, mode, token_notice, Vec::new()))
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
        steps: run.steps,
    }
}

/// `release bootstrap`: `release --new` for the crates named, or every crate
/// crates.io lacks, then `release trust` for each crate that release created.
/// A real run needs `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN`, checked
/// before any write. `--dry-run` needs neither.
pub(crate) fn bootstrap_report(
    step: &BootstrapArgs,
    before: &ReleaseArgs,
) -> Result<ReleaseReport> {
    registry_token::refuse_ci_new_crates()?;
    let after = SubcommandOverrides::read(&env::args_os().collect::<Vec<_>>())?;
    let options = step.options.clone().under(&before.options, &after);
    let (registry_token, token_notice) = optional_new_token(&options);
    let config_path = config::resolve(options.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let root = &config::root_of(&config_path);
    let owner_token = registry_token::owner_token();
    let request = bootstrap::Request {
        names: &step.crates,
        dry_run: options.dry_run(),
        scope: scope_of(&options, NewCrates::Off),
        allow: allow_of(&options),
        registry_token: registry_token.as_ref(),
        crates_io: crates_io_of(&options, owner_token.as_deref()),
        trustpub_policy: step.trustpub_policy(),
    };
    let (run, trust) = bootstrap::run(&config, &config_path, root, &request)?;
    Ok(release_report_of(
        run,
        options.writes(),
        token_notice,
        trust,
    ))
}

/// `release trust`: register trusted publishing and enforce `trustpub_only`
/// unless opted out. Needs `VERCTL_OWNER_TOKEN`, dry run included.
pub(crate) fn trust_report(args: &TrustArgs, release: &ReleaseArgs) -> Result<CratesReport> {
    let path = config::resolve(args.config_under(release))?;
    let config = forge::load_config(&path)?;
    let root = &config::root_of(&path);
    let owner_token = registry_token::owner_token();
    let crates_io = registry::CratesIo {
        index: registry::CRATES_IO_INDEX,
        api: &args.crates_io_api,
        owner_token: owner_token.as_deref(),
    };
    let request = TrustRequest::new(&args.crates, args.writes_under(release), crates_io)
        .with_policy(args.trustpub_policy());
    Ok(CratesReport {
        crates: trust::run_at(&config, &path, root, &request)?,
    })
}

/// `release asset <target>`: build the target's tarball and upload nothing,
/// so the leg needs no token. `release --assets-dir` uploads it to the draft
/// after the run reads GitHub, and before any registry upload.
/// `--config` counts before or after `asset`.
pub(crate) fn asset_report(args: &AssetArgs, release: &ReleaseArgs) -> Result<AssetsReport> {
    let path = config::resolve(args.config_under(release))?;
    let config = forge::load_config(&path)?;
    let root = &config::root_of(&path);
    let planned = assets::plan(&config, root)?;
    let own = if args.prebuilt_self { Some(assets::own_build(&planned)?) } else { None };
    let prebuilt =
        assets::prebuilt_for(&planned, &args.target, own.as_deref(), assets::BUILD_TARGET)?;
    let staged = assets::build_all(&planned, &args.target, root, prebuilt)?;
    Ok(AssetsReport {
        plan: planned,
        tarball: staged.first().map(|path| path.display().to_string()),
        prebuilt: prebuilt.map(|path| path.display().to_string()),
        notices: Vec::new(),
    })
}

/// `release packslip`: sign the packslip of the Release the config declares,
/// keyless, or with the key in `VERCTL_PACKSLIP_KEY` and no transparency-log
/// entry. The manifest and the mode a flag or its variable gives win over the
/// config's, as every option does. The config is the one named before
/// `packslip`.
pub(crate) fn packslip_report(
    args: &PackslipArgs,
    release: &ReleaseArgs,
) -> Result<PackslipReport> {
    if release.dry_run() {
        bail!("release packslip signs for real and takes no --dry-run");
    }
    let config_path = config::resolve(release.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let root = &config::root_of(&config_path);
    let declared = config
        .packslip
        .as_ref()
        .context("the config sets no `packslip`: there is no packslip to sign")?;
    let planned = assets::plan(&config, root)?;
    let tarballs = packslip::declared(&config, &planned);
    let context = PackslipContext::from_env(root, declared.pubkey.as_deref())?;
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
        notices: Vec::new(),
    })
}

/// `release asset <target> --vendored <name>`: build the set's archive for
/// the target, then upload it with its checksum unless `--dry-run`.
pub(crate) fn vendored_report(
    args: &AssetArgs,
    release: &ReleaseArgs,
    name: &str,
) -> Result<VendoredReport> {
    let path = config::resolve(args.config_under(release))?;
    let config = forge::load_config(&path)?;
    let root = &config::root_of(&path);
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
        notices: Vec::new(),
    })
}
