use std::io::Cursor;

use clap::Parser;
use indoc::indoc;
use verctl::cli::{Cli, Command, InitArgs};
use verctl::init;
use verctl_test_support::{Suite, git};

use super::drive_interactive;
use crate::prompt::{Rail, RedrawMode, StyleMode};

fn default_init_args() -> InitArgs {
    let Command::Init(args) = Cli::parse_from(["ver", "init"]).command else {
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
    let args = default_init_args();
    let mut output = Vec::new();
    // Enter (accept recommended defaults) + Enter (confirm write).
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
    let args = default_init_args();
    let mut output = Vec::new();
    // Enter (accept defaults), then 'n' (decline write).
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
