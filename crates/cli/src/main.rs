//! The `ver` binary (from crate `verctl`): parses the command line and runs
//! the chosen command.

use anyhow::{Context, Result, bail};
use ctl_core::prelude::*;
use ctl_core::shell;
use semver::Version;
use verctl::cli::{Cli, Command, ReleaseStep};
use verctl::{docs, env as ver_env};

mod commands;
mod presentation;

use commands::{
    asset_report, bootstrap_report, bump_report, check_report, ci_report, packslip_report,
    release_report, render_report, semver_report, status_report, trust_report, vendored_report,
};
use presentation::{InstructionsReport, Report, SkillReport};

/// musl's default allocator (`mallocng`) contends on a global lock under
/// parallel work, so static musl release builds allocate with mimalloc.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    App::<Cli>::new("ver")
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
    let warn_outside_mise =
        !cli.no_mise_notice && invokes_external_tools(&cli.command) && !ver_env::is_in_mise();
    let mut report = match cli.command {
        Command::Instructions => Ok(Report::Instructions(InstructionsReport::new(
            docs::render_instructions()?,
        ))),
        Command::Skill => Ok(Report::Skill(SkillReport::new(docs::render_skill()?))),
        Command::Status(args) => status_report(&args).map(Report::Status),
        Command::Check(args) => check_report(&args).map(Report::Check),
        Command::Bump(args) => bump_report(&args).map(Report::Bump),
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
        Command::Completion(command) => Ok(Report::Script(command.script("ver")?)),
    }?;
    if warn_outside_mise {
        report.push_notice(ver_env::OUTSIDE_MISE_NOTICE.to_owned());
    }
    Ok(report)
}

const fn invokes_external_tools(command: &Command) -> bool {
    match command {
        Command::Bump(_) | Command::Semver(_) => true,
        Command::Release(args) => !matches!(args.step, Some(ReleaseStep::Trust(_))),
        Command::Instructions
        | Command::Skill
        | Command::Status(_)
        | Command::Check(_)
        | Command::Render(_)
        | Command::Ci(_)
        | Command::Completion(_) => false,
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
