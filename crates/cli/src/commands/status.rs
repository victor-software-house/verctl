use std::path::Path;

use anyhow::Result;
use ctl_core::formatdoc;
use verctl::cli::StatusArgs;
use verctl::config::{self, Config};
use verctl::fragment::{self, Bump, Fragment};
use verctl::gate::Enforcement;
use verctl::github::{self, ReleaseList};
use verctl::pending::{self, Assets, pending};
use verctl::registry_token::NewCrates;
use verctl::{assets, forge, lookup, publish, release};

use crate::presentation::{
    PartialRow, ReleaseRow, StatusAssets, StatusFragment, StatusPackage, StatusReport, Unchecked,
};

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
/// ([`Enforcement`]). Reading it never fails `status`: a missing token
/// or a refused read shows the level as unknown, with the reason.
///
/// Any other error, such as a release tag on the wrong commit, fails
/// `status` in both modes. Under `--github-output`, a lookup that cannot run
/// fails it too, since the workflow must not plan from a guess.
pub(crate) fn status_report(args: &StatusArgs) -> Result<StatusReport> {
    let fragments = fragment::load_dir(&args.dir)?;
    let config_path = config::resolve(args.config.as_deref())?;
    let config = forge::load_config(&config_path)?;
    let root = &config::root_of(&config_path);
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
        unreleased_state(args, &config, &config_path, root)?
    };
    if args.vendored.is_none()
        && let Some(path) = &args.github_output
    {
        write_workflow_metadata(path, &config, root)?;
    }
    let enforcement = if args.vendored.is_some() {
        Enforcement::Unknown {
            reason: "a vendored plan reads no rules".to_owned(),
        }
    } else {
        Enforcement::read(root)
    };
    let overall = fragments
        .iter()
        .map(Fragment::max_bump)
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

/// Appends `verctl-version` and `crates-io` to `path` for the release
/// workflow's later jobs.
fn write_workflow_metadata(path: &Path, config: &Config, root: &Path) -> Result<()> {
    let crates_io = publish::has_crates_io_uploads(config, root)?;
    github::write_output(
        path,
        &formatdoc! {"
            verctl-version={version}
            crates-io={crates_io}
        ", version = env!("CARGO_PKG_VERSION")},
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
fn unreleased_state(
    args: &StatusArgs,
    config: &Config,
    config_path: &Path,
    root: &Path,
) -> Result<Unreleased> {
    let token = match &args.github_output {
        Some(_) => {
            publish::full_history(root)?;
            Some(release::resolve_token()?)
        }
        None => release::try_env_token()?,
    };
    let new_crates = if args.new_crates { NewCrates::Every } else { NewCrates::Off };
    let assets = if args.skip_assets { Assets::Skip } else { Assets::Include };
    Ok(match token {
        Some(token) => {
            match pending()
                .config(config)
                .config_path(config_path)
                .root(root)
                .token(&token)
                .assets(assets)
                .declared_assets(&[])
                .crates_io_index(&args.crates_io_index)
                .new_crates(&new_crates)
                .list(&ReleaseList::default())
                .call()
            {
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
