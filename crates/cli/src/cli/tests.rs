mod init;
mod release;
mod short_flags;

use std::ffi::OsString;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches};
use ctl_core::flags;
use ctl_core::format::FormatName;
use rstest::rstest;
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

#[rstest]
#[case::before_verb(&["verctl", "--format", "json", "render"])]
#[case::after_render(&["verctl", "render", "--format", "json"])]
#[case::after_status(&["verctl", "status", "--format", "json"])]
#[case::short_before_verb(&["verctl", "-f", "json", "render"])]
fn format_json_works_before_and_after_the_verb(#[case] args: &[&str]) {
    let cli = parse(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    assert_eq!(cli.format.format, Some(FormatName::JSON), "{args:?}");
}

/// The verbs 0.8.0 renamed, and `release --plan`, are unknown: verctl
/// keeps no hidden command or flag for an old name.
#[rstest]
#[case::publish(&["verctl", "publish", "--dry-run"], ErrorKind::InvalidSubcommand)]
#[case::assets(&["verctl", "assets", "--build", "linux-x64"], ErrorKind::InvalidSubcommand)]
#[case::version(&["verctl", "version", "--dry-run"], ErrorKind::InvalidSubcommand)]
#[case::prepare(&["verctl", "prepare", "--pr"], ErrorKind::InvalidSubcommand)]
#[case::pin(&["verctl", "pin", "--dry-run"], ErrorKind::InvalidSubcommand)]
#[case::release_plan(&["verctl", "release", "--plan"], ErrorKind::UnknownArgument)]
fn the_renamed_verbs_and_release_plan_are_unknown(#[case] words: &[&str], #[case] kind: ErrorKind) {
    let error = parse(words).expect_err("an old name must not parse");
    assert_eq!(error.kind(), kind, "{words:?}");
    assert_eq!(error.exit_code(), 2, "{words:?}");
}

#[rstest]
#[case::version("version")]
#[case::prepare("prepare")]
#[case::pin("pin")]
#[case::publish("publish")]
#[case::assets("assets")]
fn the_renamed_verbs_are_absent_from_the_command_tree(#[case] name: &str) {
    let command = Cli::command();
    assert!(command.find_subcommand(name).is_none(), "{name}");
}

#[test]
fn release_dry_run_parses() {
    parse(&["verctl", "release", "--dry-run"]).unwrap();
}

/// `--registry-token-env` takes a variable name a shell could export.
#[rstest]
#[case::cargo("CARGO_REGISTRY_TOKEN")]
#[case::node("NODE_AUTH_TOKEN")]
#[case::leading_underscore("_token2")]
fn registry_token_env_takes_a_variable_name(#[case] name: &str) {
    let cli = parse(&["verctl", "release", "--registry-token-env", name]).expect(name);
    let Command::Release(args) = cli.command else {
        panic!("expected release");
    };
    assert_eq!(args.registry_token_env, name);
}

/// Anything that is not a shell variable name fails `--registry-token-env` as
/// a usage error before any work.
#[rstest]
#[case::empty("")]
#[case::leading_digit("1TOKEN")]
#[case::hyphen("CARGO-TOKEN")]
#[case::equals("TOKEN=x")]
#[case::space("A B")]
fn registry_token_env_rejects_invalid_variable_names(#[case] name: &str) {
    let error = parse(&["verctl", "release", "--registry-token-env", name])
        .expect_err("a bad name must not parse");
    assert_eq!(error.exit_code(), 2, "{name:?}");
    assert!(
        error.to_string().contains("is not a variable name"),
        "{name:?}: {error}"
    );
}

/// `--min-version` takes a semver version before or after the verb.
#[rstest]
#[case::before_verb(&["verctl", "--min-version", "0.8.6-rc.14", "status"])]
#[case::after_verb(&["verctl", "status", "--min-version", "0.8.6-rc.14"])]
#[case::after_nested_subcommand(&[
    "verctl",
    "release",
    "asset",
    "linux-x64",
    "--min-version",
    "0.8.6-rc.14",
])]
fn min_version_is_a_global_semver_option(#[case] words: &[&str]) {
    let expected = Version::parse("0.8.6-rc.14").expect("version");
    let cli = parse(words).expect("parse");
    assert_eq!(cli.min_version.as_ref(), Some(&expected), "{words:?}");
}

/// `--min-version` defaults to `None` and rejects values that are not semver.
#[test]
fn min_version_defaults_to_none_and_rejects_non_semver() {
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
fn bump_prerelease_promote_and_package_flags() {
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
}

#[rstest]
#[case::prerelease("prerelease", "VERCTL_PRERELEASE")]
#[case::promote("promote", "VERCTL_PROMOTE")]
#[case::package("package", "VERCTL_PACKAGE")]
#[case::auto_merge_prerelease("auto-merge-prerelease", "VERCTL_AUTO_MERGE_PRERELEASE")]
fn bump_flags_read_their_variables(#[case] long_name: &str, #[case] env_name: &str) {
    let root = Cli::command();
    let bump = root.find_subcommand("bump").expect("bump");
    let arg = bump
        .get_arguments()
        .find(|arg| arg.get_long() == Some(long_name))
        .unwrap_or_else(|| panic!("missing --{long_name}"));
    assert_eq!(arg.get_env(), Some(OsString::from(env_name).as_os_str()));
}

#[test]
fn bump_auto_merge_prerelease_flags_and_no_env_on_negative() {
    assert!(!bump_from(&["--pr"]).auto_merge_prerelease());
    assert!(bump_from(&["--pr", "--auto-merge-prerelease"]).auto_merge_prerelease());
    assert!(
        !bump_from(&[
            "--pr",
            "--auto-merge-prerelease",
            "--no-auto-merge-prerelease"
        ])
        .auto_merge_prerelease()
    );
    assert!(
        bump_from(&[
            "--pr",
            "--no-auto-merge-prerelease",
            "--auto-merge-prerelease"
        ])
        .auto_merge_prerelease()
    );
    let root = Cli::command();
    let bump = root.find_subcommand("bump").expect("bump");
    let arg = bump
        .get_arguments()
        .find(|arg| arg.get_long() == Some("no-auto-merge-prerelease"))
        .expect("missing --no-auto-merge-prerelease");
    assert_eq!(arg.get_env(), None);
}
