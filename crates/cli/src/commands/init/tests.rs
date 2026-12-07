use std::io::Cursor;

use clap::Parser;
use indoc::indoc;
use verctl::cli::{Cli, Command, InitArgs};
use verctl::config::{Config, Prerelease};
use verctl::init;
use verctl_test_support::{Suite, git};

use super::{InitSession, drive_interactive, init_report};
use crate::prompt::{Rail, RedrawMode, StyleMode};

fn parse_init_args(words: &[&str]) -> InitArgs {
    let Command::Init(args) = Cli::parse_from(words).command else {
        panic!("expected init command");
    };
    args
}

#[test]
fn interactive_fast_path_accepts_defaults_and_writes_files() {
    let suite = Suite::new("init-interactive-fast-path");
    let root = suite.scenario("cargo-app");
    git(root.path(), &["init", "-b", "main"]);
    git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example-org/sample-cli.git",
        ],
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-cli"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    root.file("src/main.rs", "fn main() {}\n");

    let inspection = init::inspect(root.path()).expect("inspect");
    let args = parse_init_args(&["ver", "init"]);
    let mut output = Vec::new();
    let mut rail = Rail::scripted(
        Cursor::new(b"\r\r"),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let report = drive_interactive(
        &mut rail,
        &inspection,
        &args,
        "0.10.0-rc.8",
        Some("0123456789abcdef0123456789abcdef01234567"),
    )
    .expect("interactive fast path");

    assert!(!report.cancelled);
    assert!(report.rendered_interactively);
    assert!(root.path().join(".config/ver.toml").exists());
    assert!(root.path().join("mise.toml").exists());
    assert!(root.path().join(".github/workflows/release.yml").exists());
    assert!(root.path().join(".config/packslip.toml").exists());
    assert!(root.path().join(".changeset/README.md").exists());

    let rail_text = String::from_utf8(output).expect("utf8 rail");
    assert_eq!(rail_text.lines().last(), Some("└  Configured verctl."));
}

#[test]
fn interactive_declining_write_leaves_repository_untouched() {
    let suite = Suite::new("init-interactive-decline");
    let root = suite.scenario("go-mod");
    root.file("go.mod", "module github.com/example-org/sample-go\n");

    let inspection = init::inspect(root.path()).expect("inspect");
    let args = parse_init_args(&["ver", "init"]);
    let mut output = Vec::new();
    let mut rail = Rail::scripted(
        Cursor::new(b"\rn"),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let report = drive_interactive(&mut rail, &inspection, &args, "0.10.0-rc.8", None)
        .expect("declining write returns cancelled report");

    assert!(report.cancelled);
    assert!(!root.path().join(".config/ver.toml").exists());
}

#[test]
fn interactive_customize_flow_handles_multi_package_yaml_and_overwrite() {
    let suite = Suite::new("init-interactive-customize");
    let root = suite.scenario("polyglot");
    git(root.path(), &["init", "-b", "main"]);
    git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example-org/polyglot.git",
        ],
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "polyglot-cli"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    root.file("src/main.rs", "fn main() {}\n");
    root.file(
        "package.json",
        indoc! {r#"
            {
              "name": "@example/polyglot",
              "version": "0.1.0"
            }
        "#},
    );
    root.file(
        "mise.toml",
        indoc! {r#"
            [tools]
            rust = "1.100.0"
        "#},
    );
    root.file("release-plz.toml", "[workspace]\n");
    root.file(
        ".config/ver.yaml",
        indoc! {"
            packages:
              - name: old
                path: Cargo.toml
        "},
    );

    let inspection = init::inspect(root.path()).expect("inspect");
    let args = parse_init_args(&["ver", "init"]);
    let mut output = Vec::new();
    let script = b"n\r\r\rgithub:org:team, maintainer\rrc\r\ry\ryy";
    let mut rail = Rail::scripted(
        Cursor::new(script.as_slice()),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let report = drive_interactive(&mut rail, &inspection, &args, "0.10.0-rc.8", None)
        .expect("customize flow");

    assert!(!report.cancelled);
    let loaded = Config::load(&root.path().join(".config/ver.yaml")).expect("load ver.yaml");
    assert_eq!(loaded.packages.len(), 2);
    assert_eq!(loaded.packages[0].name, "polyglot-cli");
    assert_eq!(loaded.packages[1].name, "@example/polyglot");
    assert_eq!(
        loaded.owners,
        Some(vec!["github:org:team".to_owned(), "maintainer".to_owned()])
    );
    assert_eq!(
        loaded.packages[0].prerelease,
        Some(Prerelease::new("rc").expect("rc"))
    );
    assert!(loaded.packslip.is_some());
    assert!(root.path().join(".config/packslip.toml").exists());
}

#[test]
fn interactive_customize_dry_run_can_disable_targets_and_aux_files() {
    let suite = Suite::new("init-interactive-dry-run");
    let root = suite.scenario("cargo-bin");
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-bin"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    root.file("src/main.rs", "fn main() {}\n");

    let inspection = init::inspect(root.path()).expect("inspect");
    let args = parse_init_args(&["ver", "init", "--dry-run"]);
    let mut output = Vec::new();
    let script = b"n\x1b[B\x1b[B\r\r\r\raa\ra\r";
    let mut rail = Rail::scripted(
        Cursor::new(script.as_slice()),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let report = drive_interactive(&mut rail, &inspection, &args, "0.10.0-rc.8", None)
        .expect("dry-run customize");

    assert!(report.dry_run);
    assert_eq!(report.written, Vec::<String>::new());
    assert!(!root.path().join(".config/ver.jsonc").exists());
    let rail_text = String::from_utf8(output).expect("utf8 rail");
    assert_eq!(
        rail_text.lines().last(),
        Some("└  Dry run complete — nothing written.")
    );
}

#[test]
fn interactive_ctrl_c_and_invalid_prerelease_return_errors() {
    let suite = Suite::new("init-interactive-errors");
    let root = suite.scenario("cargo-lib");
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-lib"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    root.file("src/lib.rs", "");

    let inspection = init::inspect(root.path()).expect("inspect");
    let args = parse_init_args(&["ver", "init"]);

    let mut cancel_out = Vec::new();
    let mut cancel_rail = Rail::scripted(
        Cursor::new(b"\x03"),
        &mut cancel_out,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let cancel_err = drive_interactive(&mut cancel_rail, &inspection, &args, "0.10.0-rc.8", None)
        .expect_err("ctrl-c cancels");
    assert_eq!(cancel_err.to_string(), "init canceled");

    let mut bad_out = Vec::new();
    let bad_script = b"n\r\r\rBAD-TAG\r";
    let mut bad_rail = Rail::scripted(
        Cursor::new(bad_script.as_slice()),
        &mut bad_out,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let bad_err = drive_interactive(&mut bad_rail, &inspection, &args, "0.10.0-rc.8", None)
        .expect_err("invalid prerelease fails");
    assert_eq!(bad_err.to_string(), "invalid prerelease tag");
}

#[test]
fn init_report_with_path_errors_when_no_manifests_exist() {
    let suite = Suite::new("init-empty-dir");
    let root = suite.scenario("empty");
    let path_str = root.path().to_str().expect("utf8 path");
    let args = parse_init_args(&["ver", "init", "--yes", "--path", path_str]);

    let err =
        init_report(&args, InitSession::NonInteractive).expect_err("empty repository must fail");
    assert!(
        err.to_string().contains("no supported package manifests"),
        "{err}"
    );
}
