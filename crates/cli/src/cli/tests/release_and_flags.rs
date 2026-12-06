use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use clap::CommandFactory;
use clap::error::ErrorKind;
use ctl_core::format::Formats;
use verctl_core::config::Attest;
use verctl_registry::CRATES_IO_API;

use super::super::{Cli, Command, ReleaseStep, SubcommandOverrides};
use super::{super as parent, bump_from, parse};

/// `release packslip` reads each plan value from its flag, and an
/// `--attest` that is not `true`, `link`, or `false` fails to parse.
#[test]
fn release_packslip_takes_the_plan_values() {
    let cli = parse(&[
        "verctl",
        "release",
        "packslip",
        "--manifest",
        ".config/packslip.toml",
        "--tag",
        "v1.2.0",
        "--release-version",
        "1.2.0",
        "--commit",
        "abc",
        "--attest",
        "link",
        "--assets-dir",
        "assets",
    ])
    .expect("parse");
    let Command::Release(parent::ReleaseArgs {
        step: Some(ReleaseStep::Packslip(packslip)),
        options: _,
    }) = cli.command
    else {
        panic!("expected release packslip");
    };
    assert_eq!(
        packslip.manifest.as_deref(),
        Some(Path::new(".config/packslip.toml"))
    );
    assert_eq!(packslip.attest, Some(Attest::Link));
    assert_eq!(packslip.release_version, "1.2.0");
    assert_eq!(packslip.assets_dir, Path::new("assets"));
    let error = parse(&[
        "verctl",
        "release",
        "packslip",
        "--tag",
        "v1.2.0",
        "--release-version",
        "1.2.0",
        "--commit",
        "abc",
        "--attest",
        "maybe",
        "--assets-dir",
        "assets",
    ])
    .expect_err("maybe is no mode");
    assert_eq!(error.exit_code(), 2);
}

/// `release asset` takes its target as an argument or from
/// `VERCTL_TARGET`, so a workflow sets `env:` and runs the bare verb.
#[test]
fn release_asset_takes_its_target() {
    let cli = parse(&["verctl", "release", "asset", "linux-x64", "--dry-run"]).expect("parse");
    let Command::Release(parent::ReleaseArgs {
        step: Some(ReleaseStep::Asset(asset)),
        options: _,
    }) = cli.command
    else {
        panic!("expected release asset");
    };
    assert_eq!(asset.target, "linux-x64");
    assert!(asset.dry_run());
    let command = Cli::command();
    let asset = command
        .find_subcommand("release")
        .and_then(|release| release.find_subcommand("asset"))
        .expect("release asset");
    let target = asset
        .get_arguments()
        .find(|arg| arg.get_id() == "target")
        .expect("target");
    assert_eq!(
        target.get_env(),
        Some(OsString::from("VERCTL_TARGET").as_os_str())
    );
}

/// `release asset --prebuilt-self` reads `VERCTL_PREBUILT_SELF` and refuses
/// to combine with `--vendored`, whose archive packs more than one binary.
/// `--prebuilt` and `--prebuilt-triple` are gone.
#[test]
fn release_asset_takes_prebuilt_self() {
    let cli =
        parse(&["verctl", "release", "asset", "linux-x64", "--prebuilt-self"]).expect("parse");
    let Command::Release(parent::ReleaseArgs {
        step: Some(ReleaseStep::Asset(asset)),
        options: _,
    }) = cli.command
    else {
        panic!("expected release asset");
    };
    assert!(asset.prebuilt_self);
    let command = Cli::command();
    let prebuilt_self = command
        .find_subcommand("release")
        .and_then(|release| release.find_subcommand("asset"))
        .and_then(|asset| {
            asset
                .get_arguments()
                .find(|arg| arg.get_id() == "prebuilt_self")
        })
        .expect("prebuilt_self");
    assert_eq!(
        prebuilt_self.get_env(),
        Some(OsString::from("VERCTL_PREBUILT_SELF").as_os_str())
    );
    let error = parse(&[
        "verctl",
        "release",
        "asset",
        "linux-x64",
        "--prebuilt-self",
        "--vendored",
        "libexample",
    ])
    .expect_err("--prebuilt-self and --vendored must not combine");
    assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
    for words in [
        [
            "verctl",
            "release",
            "asset",
            "linux-x64",
            "--prebuilt",
            "build/verctl",
        ],
        [
            "verctl",
            "release",
            "asset",
            "linux-x64",
            "--prebuilt-triple",
            "x86_64-unknown-linux-gnu",
        ],
    ] {
        let error = parse(&words).expect_err("the old flags are gone");
        assert_eq!(error.kind(), ErrorKind::UnknownArgument, "{words:?}");
    }
}

/// The release workflow sets these and runs the bare verb, so each must
/// read its variable at subcommand depth.
#[test]
fn release_flags_read_their_variables() {
    let command = Cli::command();
    let release = command.find_subcommand("release").expect("release");
    for (id, variable) in [
        ("skip_assets", "VERCTL_SKIP_ASSETS"),
        ("declared_assets", "VERCTL_DECLARED_ASSETS"),
        ("releases_only", "VERCTL_RELEASES_ONLY"),
        ("allow_workflow_change", "VERCTL_ALLOW_WORKFLOW_CHANGE"),
        (
            "allow_off_default_branch",
            "VERCTL_ALLOW_OFF_DEFAULT_BRANCH",
        ),
        ("config", "VERCTL_CONFIG"),
        ("registry_token_env", "VERCTL_REGISTRY_TOKEN_ENV"),
        ("crates_io_api", "VERCTL_CRATES_IO_API"),
        ("crates_io_index", "VERCTL_CRATES_IO_INDEX"),
        ("new_crates", "VERCTL_NEW"),
    ] {
        let arg = release
            .get_arguments()
            .find(|arg| arg.get_id() == id)
            .unwrap_or_else(|| panic!("{id}"));
        assert_eq!(
            arg.get_env(),
            Some(OsString::from(variable).as_os_str()),
            "{id}"
        );
    }
}

/// `release bootstrap` takes crate names and every option `release`
/// takes, and `release trust` takes crate names and the API root. A
/// switch written before the step still counts, and each flag reads its
/// variable.
#[test]
fn release_bootstrap_and_trust_take_crates_and_flags() {
    let words = [
        "verctl",
        "release",
        "--dry-run",
        "bootstrap",
        "demo-core",
        "demo-cli",
        "--skip-assets",
        "--assets-dir",
        "tarballs",
        "--allow-workflow-change",
        "--registry-token-env",
        "NODE_AUTH_TOKEN",
        "--crates-io-api",
        "http://api.test",
        "--crates-io-index",
        "http://index.test",
    ];
    let cli = parse(&words).expect("parse");
    let Command::Release(release) = cli.command else {
        panic!("expected release");
    };
    let Some(ReleaseStep::Bootstrap(bootstrap)) = &release.step else {
        panic!("expected release bootstrap");
    };
    assert_eq!(bootstrap.crates, ["demo-core", "demo-cli"]);
    assert!(!bootstrap.options.dry_run());
    let raw: Vec<OsString> = words.iter().map(OsString::from).collect();
    let after = SubcommandOverrides::read(&raw).expect("sources");
    let options = bootstrap.options.clone().under(&release.options, &after);
    assert!(options.dry_run());
    assert!(options.skip_assets);
    assert!(options.allow.allow_workflow_change);
    assert_eq!(options.assets_dir.as_deref(), Some(Path::new("tarballs")));
    assert_eq!(options.registry_token_env, "NODE_AUTH_TOKEN");
    assert_eq!(options.crates_io_api, "http://api.test");
    assert_eq!(options.crates_io_index, "http://index.test");
    assert_eq!(options.config, None);

    let cli = parse(&["verctl", "release", "trust", "-n", "-c", "other.yaml"]).expect("parse");
    let Command::Release(release) = cli.command else {
        panic!("expected release");
    };
    let Some(ReleaseStep::Trust(trust)) = &release.step else {
        panic!("expected release trust");
    };
    assert_eq!(trust.crates, Vec::<String>::new());
    assert!(trust.dry_run_under(&release));
    assert_eq!(trust.config_under(&release), Some(Path::new("other.yaml")));
    assert_eq!(trust.crates_io_api, CRATES_IO_API);

    let command = Cli::command();
    let release = command.find_subcommand("release").expect("release");
    for (step, ids) in [
        (
            "bootstrap",
            [
                ("config", "VERCTL_CONFIG"),
                ("skip_assets", "VERCTL_SKIP_ASSETS"),
                ("registry_token_env", "VERCTL_REGISTRY_TOKEN_ENV"),
                ("crates_io_api", "VERCTL_CRATES_IO_API"),
                ("crates_io_index", "VERCTL_CRATES_IO_INDEX"),
            ]
            .as_slice(),
        ),
        (
            "trust",
            [
                ("config", "VERCTL_CONFIG"),
                ("crates_io_api", "VERCTL_CRATES_IO_API"),
            ]
            .as_slice(),
        ),
        (
            "packslip",
            [
                ("manifest", "VERCTL_MANIFEST"),
                ("tag", "VERCTL_TAG"),
                ("release_version", "VERCTL_RELEASE_VERSION"),
                ("commit", "VERCTL_COMMIT"),
                ("attest", "VERCTL_ATTEST"),
                ("assets_dir", "VERCTL_ASSETS_DIR"),
            ]
            .as_slice(),
        ),
    ] {
        let step_command = release.find_subcommand(step).expect(step);
        for (id, variable) in ids {
            let arg = step_command
                .get_arguments()
                .find(|arg| arg.get_id() == *id)
                .unwrap_or_else(|| panic!("{step} {id}"));
            assert_eq!(
                arg.get_env(),
                Some(OsString::from(*variable).as_os_str()),
                "{step} {id}"
            );
        }
    }
}

/// `release --new` and `status --new` read `VERCTL_NEW`, and
/// `--bootstrap` is no option of either: the old name is not kept.
#[test]
fn new_replaces_bootstrap_as_a_flag() {
    let cli = parse(&["verctl", "release", "--new"]).expect("parse");
    let Command::Release(release) = cli.command else {
        panic!("expected release");
    };
    assert!(release.new_crates);
    let cli = parse(&["verctl", "status", "--new"]).expect("parse");
    let Command::Status(status) = cli.command else {
        panic!("expected status");
    };
    assert!(status.new_crates);
    let command = Cli::command();
    for verb in ["release", "status"] {
        let arg = command
            .find_subcommand(verb)
            .and_then(|verb| {
                verb.get_arguments()
                    .find(|arg| arg.get_id() == "new_crates")
            })
            .expect(verb);
        assert_eq!(
            arg.get_env(),
            Some(OsString::from("VERCTL_NEW").as_os_str()),
            "{verb}"
        );
    }
    for words in [
        ["verctl", "release", "--bootstrap"].as_slice(),
        ["verctl", "status", "--bootstrap"].as_slice(),
    ] {
        let error = parse(words).expect_err("--bootstrap is gone");
        assert_eq!(error.exit_code(), 2, "{words:?}");
    }
}

/// The options of `release bootstrap` that `release` takes before the
/// verb: each valued one keeps the value written before the verb, unless
/// the verb's own flag sets it. `release --crates-io-api <staging>
/// bootstrap` therefore reads staging and not production crates.io.
#[test]
fn options_before_the_verb_reach_bootstrap() {
    let merged = |words: &[&str]| {
        let cli = parse(words).expect("parse");
        let Command::Release(release) = cli.command else {
            panic!("expected release");
        };
        let Some(ReleaseStep::Bootstrap(bootstrap)) = &release.step else {
            panic!("expected release bootstrap");
        };
        let raw: Vec<OsString> = words.iter().map(OsString::from).collect();
        let after = SubcommandOverrides::read(&raw).expect("sources");
        bootstrap.options.clone().under(&release.options, &after)
    };
    let before = merged(&[
        "verctl",
        "release",
        "--crates-io-api",
        "http://staging.test/api",
        "--crates-io-index",
        "http://staging.test/index",
        "--registry-token-env",
        "NODE_AUTH_TOKEN",
        "-c",
        "other.yaml",
        "bootstrap",
    ]);
    assert_eq!(before.crates_io_api, "http://staging.test/api");
    assert_eq!(before.crates_io_index, "http://staging.test/index");
    assert_eq!(before.registry_token_env, "NODE_AUTH_TOKEN");
    assert_eq!(before.config.as_deref(), Some(Path::new("other.yaml")));
    let both = merged(&[
        "verctl",
        "release",
        "--crates-io-api",
        "http://staging.test/api",
        "-c",
        "other.yaml",
        "bootstrap",
        "--crates-io-api",
        "http://after.test/api",
        "-c",
        "after.yaml",
    ]);
    assert_eq!(both.crates_io_api, "http://after.test/api");
    assert_eq!(both.config.as_deref(), Some(Path::new("after.yaml")));
    let neither = merged(&["verctl", "release", "bootstrap"]);
    assert_eq!(neither.crates_io_api, CRATES_IO_API);
    assert_eq!(neither.config, None);
}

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
