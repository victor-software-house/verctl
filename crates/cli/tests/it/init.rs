//! End-to-end tests for `ver init` brownfield onboarding.

use std::fs;
use std::path::Path;

use indoc::{formatdoc, indoc};
use verctl::config::Config;

use crate::common::{Suite, git, on_default_branch, stderr, stdout, verctl};

fn init_sample_git_repo(dir: &Path) {
    git(dir, &["init", "-b", "main"]);
    git(
        dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example-org/sample-app.git",
        ],
    );
}

#[test]
fn init_fails_fast_on_non_tty_without_yes_or_flags() {
    let suite = Suite::new("it-init-non-tty");
    let root = suite.scenario("cargo");
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-app"
            version = "0.1.0"
            edition = "2024"
        "#},
    );

    let output = verctl()
        .current_dir(root.path())
        .args(["init"])
        .output()
        .expect("run ver init");
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(err.contains("--yes"), "{err}");
    assert!(!root.path().join(".config/ver.toml").exists());
}

#[test]
fn init_yes_adopts_cargo_bin_repo_and_passes_ver_check() {
    let suite = Suite::new("it-init-yes");
    let root = suite.scenario("cargo-bin");
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-app"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    root.file("src/main.rs", "fn main() {}\n");
    root.file("Cargo.lock", "version = 4\n");
    root.file(
        "mise.toml",
        indoc! {r#"
            # Existing mise config
            [tools]
            rust = "1.100.0"

            [tasks.verify]
            run = "cargo test"
        "#},
    );
    on_default_branch(&root);

    let output = verctl()
        .current_dir(root.path())
        .args([
            "init",
            "--yes",
            "--owners",
            "maintainer",
            "--workflow-ref",
            "0123456789abcdef0123456789abcdef01234567",
        ])
        .output()
        .expect("run ver init --yes");
    assert!(output.status.success(), "{}", stderr(&output));

    let loaded = Config::load(&root.path().join(".config/ver.toml")).expect("valid ver.toml");
    assert_eq!(loaded.packages[0].name, "sample-app");
    assert_eq!(loaded.owners, Some(vec!["maintainer".to_owned()]));
    assert!(loaded.assets.is_some());
    assert!(loaded.packslip.is_some());

    let mise = fs::read_to_string(root.path().join("mise.toml")).expect("read mise.toml");
    let expected_mise = formatdoc! {r#"
        # Existing mise config
        [tools]
        rust = "1.100.0"
        "packslip:victor-software-house/verctl" = {{ version = "{version}", lazy = true, lazy_bins = ["ver"] }}
        packslip = {{ version = "1.11.5", lazy = true, lazy_bins = ["packslip"] }}

        [tasks.verify]
        run = "cargo test"
    "#, version = env!("CARGO_PKG_VERSION")};
    assert_eq!(mise, expected_mise);

    // Re-running with the same options is idempotent (`unchanged`).
    let rerun = verctl()
        .current_dir(root.path())
        .args([
            "init",
            "--yes",
            "--owners",
            "maintainer",
            "--workflow-ref",
            "0123456789abcdef0123456789abcdef01234567",
            "--format",
            "json",
        ])
        .output()
        .expect("re-run ver init");
    assert!(rerun.status.success(), "{}", stderr(&rerun));
    let body: serde_json::Value = serde_json::from_str(&stdout(&rerun)).expect("parse rerun JSON");
    assert_eq!(body["written"].as_array().map(Vec::len), Some(0));
    assert!(
        body["unchanged"]
            .as_array()
            .is_some_and(|items| items.len() >= 4)
    );

    // Generated config passes `ver check` once `.config/packslip.toml` is
    // tracked.
    git(root.path(), &["add", ".config/packslip.toml"]);
    let check = verctl()
        .current_dir(root.path())
        .args(["check"])
        .output()
        .expect("run ver check");
    assert!(check.status.success(), "{}", stderr(&check));
}

#[test]
fn init_json_under_clicolor_force_emits_zero_ansi_and_respects_dry_run() {
    let suite = Suite::new("it-init-json-color");
    let root = suite.scenario("bun-pkg");
    init_sample_git_repo(root.path());
    root.file(
        "package.json",
        indoc! {r#"
            {
              "name": "@example/sdk",
              "version": "0.1.0",
              "packageManager": "bun@1.3.0"
            }
        "#},
    );
    root.file("bun.lock", "");

    let output = verctl()
        .current_dir(root.path())
        .env("CLICOLOR_FORCE", "1")
        .env("FORCE_COLOR", "3")
        .env("VERCTL_YES", "true")
        .args([
            "init",
            "--dry-run",
            "--config-format",
            "yaml",
            "--format",
            "json",
        ])
        .output()
        .expect("run ver init --dry-run --format json");
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!output.stdout.contains(&0x1b), "JSON must not contain ESC");

    let value: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("parse JSON output");
    assert_eq!(value["dry_run"], serde_json::Value::Bool(true));
    assert_eq!(value["packages"][0]["name"], "@example/sdk");
    assert_eq!(value["packages"][0]["via"], "bun");
    assert!(!root.path().join(".config/ver.yaml").exists());
}

#[test]
fn init_accepts_explicit_flags_and_input_document_without_yes() {
    let suite = Suite::new("it-init-input-doc");
    let root = suite.scenario("python-pkg");
    root.file(
        "pyproject.toml",
        indoc! {r#"
            [project]
            name = "sample-py"
            version = "0.2.0"
        "#},
    );
    root.file(
        "init-spec.yaml",
        indoc! {"
            config-format: jsonc
            no-mise: true
            no-workflow: true
            no-changeset: true
        "},
    );

    let output = verctl()
        .current_dir(root.path())
        .args(["init", "--input", "init-spec.yaml"])
        .output()
        .expect("run ver init --input");
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(root.path().join(".config/ver.jsonc").exists());
    assert!(!root.path().join("mise.toml").exists());
    assert!(!root.path().join(".github/workflows/release.yml").exists());
    assert!(!root.path().join(".changeset/README.md").exists());
}

#[test]
fn init_skips_custom_config_unless_force_is_passed() {
    let suite = Suite::new("it-init-force");
    let root = suite.scenario("existing-ver");
    root.file("VERSION", "0.1.0\n");
    let custom = indoc! {r#"
        [[packages]]
        name = "custom-name"
        path = "VERSION"
    "#};
    root.file(".config/ver.toml", custom);

    let keep = verctl()
        .current_dir(root.path())
        .args([
            "init",
            "--yes",
            "--no-mise",
            "--no-workflow",
            "--no-changeset",
        ])
        .output()
        .expect("run ver init keep");
    assert!(keep.status.success(), "{}", stderr(&keep));
    assert_eq!(
        fs::read_to_string(root.path().join(".config/ver.toml")).expect("read config"),
        custom
    );

    let forced = verctl()
        .current_dir(root.path())
        .args([
            "init",
            "--force",
            "--no-mise",
            "--no-workflow",
            "--no-changeset",
        ])
        .output()
        .expect("run ver init --force");
    assert!(forced.status.success(), "{}", stderr(&forced));
    let overwritten =
        fs::read_to_string(root.path().join(".config/ver.toml")).expect("read forced config");
    assert_ne!(overwritten, custom);
}
