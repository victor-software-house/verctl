mod release;
mod short_flags;

use std::ffi::OsString;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches};
use ctl_core::flags;
use ctl_core::format::FormatName;
use semver::Version;
use verctl_core::config::Prerelease;

use super::{Check, Cli, Command, DefaultedOption, SubcommandOverrides};

/// Parse as `App` does: variables the command line overrules are unbound
/// first, so an ambient `VERCTL_*` cannot change what a test asserts.
fn parse(words: &[&str]) -> Result<Cli, clap::Error> {
    let raw: Vec<OsString> = words.iter().map(OsString::from).collect();
    let command = flags::env_under_flags(Cli::command(), &raw)?;
    Cli::from_arg_matches(&command.try_get_matches_from(raw)?)
}

fn bump_from(args: &[&str]) -> super::BumpArgs {
    let mut words = vec!["verctl", "bump"];
    words.extend_from_slice(args);
    match parse(&words).expect("parse") {
        Cli {
            command: Command::Bump(args),
            format: _,
            color: _,
            min_version: _,
            no_mise_notice: _,
        } => args,
        _ => panic!("expected bump"),
    }
}

#[test]
fn bump_defaults_to_local() {
    let args = bump_from(&[]);
    assert!(!args.open_pr());
    assert!(!args.no_pr);
    assert!(!args.pr);
}

#[test]
fn bump_no_pr_is_local() {
    let args = bump_from(&["--no-pr"]);
    assert!(!args.open_pr());
    assert!(args.no_pr);
}

#[test]
fn bump_pr_is_settable() {
    let args = bump_from(&["--pr"]);
    assert!(args.open_pr());
    assert!(args.pr);
    assert!(!args.no_pr);
}

#[test]
fn last_pr_flag_wins() {
    assert!(!bump_from(&["--pr", "--no-pr"]).open_pr());
    assert!(bump_from(&["--no-pr", "--pr"]).open_pr());
}

fn checks_from(args: &[&str]) -> Vec<Check> {
    let mut words = vec!["verctl", "check"];
    words.extend_from_slice(args);
    match parse(&words).expect("parse") {
        Cli {
            command: Command::Check(args),
            format: _,
            color: _,
            min_version: _,
            no_mise_notice: _,
        } => args.selected(),
        _ => panic!("expected check"),
    }
}

/// Bare `check` runs the offline checks. Names run once each, in the
/// order `Check` declares them, and `--all` runs every check.
#[test]
fn check_runs_the_checks_it_names() {
    assert_eq!(checks_from(&[]), [Check::Fragments, Check::Served]);
    assert_eq!(
        checks_from(&["versions", "served"]),
        [Check::Served, Check::Versions]
    );
    assert_eq!(checks_from(&["versions", "versions"]), [Check::Versions]);
    assert_eq!(
        checks_from(&["trust", "registry"]),
        [Check::Registry, Check::Trust]
    );
    let every = [
        Check::Fragments,
        Check::Served,
        Check::Versions,
        Check::Registry,
        Check::Trust,
    ];
    assert_eq!(checks_from(&["--all"]), every);
    assert_eq!(checks_from(&["-a"]), every);
    assert_eq!(checks_from(&["-a", "versions"]), every);
}

/// An unknown name fails the parse and lists the known ones.
#[test]
fn an_unknown_check_lists_the_known_names() {
    let error = parse(&["verctl", "check", "release"]).expect_err("release is no check");
    assert_eq!(error.kind(), ErrorKind::InvalidValue);
    assert_eq!(error.exit_code(), 2);
    assert!(
        error
            .to_string()
            .contains("[possible values: fragments, served, versions, registry, trust]"),
        "{error}"
    );
}

/// `check --versions` is gone, with no hidden flag: `check versions`
/// replaced it.
#[test]
fn check_takes_no_versions_flag() {
    let error = parse(&["verctl", "check", "--versions"]).expect_err("--versions is gone");
    assert_eq!(error.kind(), ErrorKind::UnknownArgument);
    assert_eq!(error.exit_code(), 2);
}

#[test]
fn preview_is_dry_run() {
    assert!(bump_from(&["--preview"]).dry_run());
    assert!(bump_from(&["--dry-run"]).dry_run());
    assert!(bump_from(&["-n"]).dry_run());
}

#[test]
fn format_json_works_before_and_after_the_verb() {
    for args in [
        ["verctl", "--format", "json", "render"].as_slice(),
        ["verctl", "render", "--format", "json"].as_slice(),
        ["verctl", "status", "--format", "json"].as_slice(),
        ["verctl", "-f", "json", "render"].as_slice(),
    ] {
        let cli = parse(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        assert_eq!(cli.format.format, Some(FormatName::JSON), "{args:?}");
    }
}

/// The verbs 0.8.0 renamed, and `release --plan`, are unknown: verctl
/// keeps no hidden command or flag for an old name.
#[test]
fn the_renamed_verbs_and_release_plan_are_unknown() {
    for (words, kind) in [
        (
            ["verctl", "publish", "--dry-run"].as_slice(),
            ErrorKind::InvalidSubcommand,
        ),
        (
            ["verctl", "assets", "--build", "linux-x64"].as_slice(),
            ErrorKind::InvalidSubcommand,
        ),
        (
            ["verctl", "version", "--dry-run"].as_slice(),
            ErrorKind::InvalidSubcommand,
        ),
        (
            ["verctl", "prepare", "--pr"].as_slice(),
            ErrorKind::InvalidSubcommand,
        ),
        (
            ["verctl", "pin", "--dry-run"].as_slice(),
            ErrorKind::InvalidSubcommand,
        ),
        (
            ["verctl", "release", "--plan"].as_slice(),
            ErrorKind::UnknownArgument,
        ),
    ] {
        let error = parse(words).expect_err("an old name must not parse");
        assert_eq!(error.kind(), kind, "{words:?}");
        assert_eq!(error.exit_code(), 2, "{words:?}");
    }
    let command = Cli::command();
    for name in ["version", "prepare", "pin", "publish", "assets"] {
        assert!(command.find_subcommand(name).is_none(), "{name}");
    }
    parse(&["verctl", "release", "--dry-run"]).unwrap();
}

/// `--registry-token-env` takes a variable name a shell could export, and
/// anything else fails the parse as a usage error before any work.
#[test]
fn registry_token_env_takes_a_variable_name() {
    for name in ["CARGO_REGISTRY_TOKEN", "NODE_AUTH_TOKEN", "_token2"] {
        let cli = parse(&["verctl", "release", "--registry-token-env", name]).expect(name);
        let Command::Release(args) = cli.command else {
            panic!("expected release");
        };
        assert_eq!(args.registry_token_env, name);
    }
    for name in ["", "1TOKEN", "CARGO-TOKEN", "TOKEN=x", "A B"] {
        let error = parse(&["verctl", "release", "--registry-token-env", name])
            .expect_err("a bad name must not parse");
        assert_eq!(error.exit_code(), 2, "{name:?}");
        assert!(
            error.to_string().contains("is not a variable name"),
            "{name:?}: {error}"
        );
    }
}

/// `--min-version` takes a semver version before or after the verb, and a
/// value that is no version is a usage error.
#[test]
fn min_version_is_a_global_semver_option() {
    let expected = Version::parse("0.8.6-rc.14").expect("version");
    for words in [
        ["verctl", "--min-version", "0.8.6-rc.14", "status"].as_slice(),
        ["verctl", "status", "--min-version", "0.8.6-rc.14"].as_slice(),
        [
            "verctl",
            "release",
            "asset",
            "linux-x64",
            "--min-version",
            "0.8.6-rc.14",
        ]
        .as_slice(),
    ] {
        let cli = parse(words).expect("parse");
        assert_eq!(cli.min_version.as_ref(), Some(&expected), "{words:?}");
    }
    assert_eq!(
        parse(&["verctl", "status"]).expect("parse").min_version,
        None
    );
    let error = parse(&["verctl", "status", "--min-version", "rc14"]).expect_err("no version");
    assert_eq!(error.kind(), ErrorKind::ValueValidation);
}

/// `App` parses a repeated flag, as the last one wins, and
/// `SubcommandOverrides` parses the same command line the same way instead
/// of failing on it.
#[test]
fn after_verb_parses_what_the_app_parses() {
    let raw: Vec<OsString> = [
        "verctl",
        "release",
        "bootstrap",
        "--crates-io-api",
        "http://first.test/api",
        "--crates-io-api",
        "http://second.test/api",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    let after = SubcommandOverrides::read(&raw).expect("sources");
    assert!(after.has(DefaultedOption::CratesIoApi));
    assert!(!after.has(DefaultedOption::RegistryTokenEnv));
    let cli = parse(&["verctl", "release", "bootstrap", "--crates-io-api", "a"]).expect("parse");
    assert!(matches!(cli.command, Command::Release(_)));
}

/// No command takes a version to publish: `--version` on `release
/// bootstrap` is a usage error, so nothing publishes a name at a version
/// the manifest does not contain.
#[test]
fn release_bootstrap_takes_no_version() {
    let error = parse(&["verctl", "release", "bootstrap", "--version", "0.0.0"])
        .expect_err("--version is no option of bootstrap");
    assert_eq!(error.exit_code(), 2);
}

#[test]
fn bump_prerelease_promote_and_package_flags_and_env() {
    let args = bump_from(&["--prerelease", "rc", "--package", "core,cli"]);
    assert_eq!(args.prerelease.as_ref().map(Prerelease::as_str), Some("rc"));
    assert!(!args.promote);
    assert_eq!(args.packages, ["core", "cli"]);

    let args = bump_from(&["--promote", "--package", "core"]);
    assert!(args.promote);
    assert!(args.prerelease.is_none());
    assert_eq!(args.packages, ["core"]);

    let old_flag = parse(&["verctl", "bump", "--graduate"]).expect_err("--graduate is gone");
    assert_eq!(old_flag.kind(), ErrorKind::UnknownArgument);
    assert_eq!(old_flag.exit_code(), 2);

    let root = Cli::command();
    let bump = root.find_subcommand("bump").expect("bump");
    for (long_name, env_name) in [
        ("prerelease", "VERCTL_PRERELEASE"),
        ("promote", "VERCTL_PROMOTE"),
        ("package", "VERCTL_PACKAGE"),
    ] {
        let arg = bump
            .get_arguments()
            .find(|arg| arg.get_long() == Some(long_name))
            .unwrap_or_else(|| panic!("missing --{long_name}"));
        assert_eq!(arg.get_env(), Some(OsString::from(env_name).as_os_str()));
    }
}
