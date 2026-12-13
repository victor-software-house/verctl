use std::collections::BTreeSet;
use std::path::Path;

use clap::CommandFactory;
use ctl_core::format::Formats;

use super::super::{Cli, Command, ReleaseStep};
use super::{bump_from, parse};

fn assert_no_short_collisions(command: &clap::Command, inherited: &BTreeSet<char>) {
    let mut seen = inherited.clone();
    let mut next_inherited = inherited.clone();
    for arg in command.get_arguments() {
        let Some(short) = arg.get_short() else {
            continue;
        };
        assert!(
            seen.insert(short),
            "command {:?} defines colliding short flag -{short} on {:?}",
            command.get_name(),
            arg.get_id()
        );
        if arg.is_global_set() {
            next_inherited.insert(short);
        }
    }
    for sub in command.get_subcommands() {
        assert_no_short_collisions(sub, &next_inherited);
    }
}

#[test]
fn hand_typed_short_flags_parse_without_collisions() {
    let root = Formats::builtin().augment(Cli::command());
    root.clone().debug_assert();
    assert_no_short_collisions(&root, &BTreeSet::new());

    let Command::Status(args) = parse(&["verctl", "status", "-v", "libfoo", "-s", "-N"])
        .expect("status short flags")
        .command
    else {
        panic!("expected status command");
    };
    assert_eq!(args.vendored.as_deref(), Some("libfoo"));
    assert!(args.skip_assets);
    assert!(args.new_crates);

    assert!(bump_from(&["-p"]).open_pr());
    assert!(!bump_from(&["-p", "-P"]).open_pr());

    let Command::Init(args) = parse(&["verctl", "init", "-y", "-n"])
        .expect("init short flags")
        .command
    else {
        panic!("expected init command");
    };
    assert!(args.yes);
    assert!(args.dry_run());

    let Command::Release(args) = parse(&[
        "verctl", "release", "-s", "-r", "-a", "dist", "-N", "-W", "-B",
    ])
    .expect("release short flags")
    .command
    else {
        panic!("expected release command");
    };
    assert!(args.skip_assets);
    assert!(args.releases_only);
    assert_eq!(args.assets_dir.as_deref(), Some(Path::new("dist")));
    assert!(args.new_crates);
    assert!(args.allow.allow_workflow_change);
    assert!(args.allow.allow_off_default_branch);

    let Command::Release(args) =
        parse(&["verctl", "release", "asset", "linux-x64", "-v", "libfoo"])
            .expect("release asset short flags")
            .command
    else {
        panic!("expected release command");
    };
    let Some(ReleaseStep::Asset(asset)) = args.step else {
        panic!("expected asset step");
    };
    assert_eq!(asset.vendored.as_deref(), Some("libfoo"));

    let Command::Release(args) = parse(&["verctl", "release", "bootstrap", "-T", "-s", "-N"])
        .expect("release bootstrap short flags")
        .command
    else {
        panic!("expected release command");
    };
    let Some(ReleaseStep::Bootstrap(bootstrap)) = args.step else {
        panic!("expected bootstrap step");
    };
    assert!(bootstrap.allow_token_publish);
    assert!(bootstrap.options.skip_assets);
    assert!(bootstrap.options.new_crates);

    let Command::Release(args) = parse(&["verctl", "release", "trust", "-T"])
        .expect("release trust short flags")
        .command
    else {
        panic!("expected release command");
    };
    let Some(ReleaseStep::Trust(trust)) = args.step else {
        panic!("expected trust step");
    };
    assert!(trust.allow_token_publish);
}

#[test]
fn ci_only_flags_stay_long_only() {
    let root = Cli::command();
    let assert_long_only = |path: &[&str], long_names: &[&str]| {
        let mut current = &root;
        for segment in path {
            current = current
                .find_subcommand(segment)
                .unwrap_or_else(|| panic!("missing subcommand {segment:?}"));
        }
        for long_name in long_names {
            let arg = current
                .get_arguments()
                .find(|arg| arg.get_long() == Some(*long_name))
                .unwrap_or_else(|| panic!("missing --{long_name} on {path:?}"));
            assert_eq!(
                arg.get_short(),
                None,
                "CI-only option --{long_name} on {path:?} must stay long-only"
            );
        }
    };

    assert_long_only(&[], &["min-version"]);
    assert_long_only(&["ci"], &["github-output"]);
    assert_long_only(&["status"], &["github-output", "crates-io-index"]);
    assert_long_only(
        &["check"],
        &["crates-io-api", "crates-io-index", "release-wait"],
    );
    assert_long_only(
        &["release"],
        &[
            "declared-assets",
            "stage-missing",
            "github-output",
            "allow-static-registry-token",
            "registry-token-env",
            "crates-io-api",
            "crates-io-index",
        ],
    );
    assert_long_only(&["release", "asset"], &["prebuilt-self"]);
    assert_long_only(
        &["release", "packslip"],
        &[
            "manifest",
            "tag",
            "release-version",
            "commit",
            "attest",
            "assets-dir",
        ],
    );
    assert_long_only(&["release", "trust"], &["crates-io-api"]);
}
