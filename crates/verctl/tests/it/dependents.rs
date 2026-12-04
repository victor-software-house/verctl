//! End-to-end tests for rewriting out-of-range workspace dependency
//! requirements during `verctl version` and verifying them in `verctl check
//! versions` (`VER-105`).

use std::path::Path;
use std::process::Output;
use std::{env, fs};

use indoc::indoc;
use tempfile::TempDir;

use crate::common;

fn write_file(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn setup_cargo_workspace() -> TempDir {
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: core
                path: crates/core/Cargo.toml
              - name: app
                path: crates/app/Cargo.toml
        "},
    );
    write_file(
        root.path(),
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "2"
            members = ["crates/core", "crates/app"]
        "#},
    );
    write_file(
        root.path(),
        "crates/core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "core"
            version = "0.3.2"
            edition = "2024"
        "#},
    );
    write_file(root.path(), "crates/core/src/lib.rs", "");
    write_file(
        root.path(),
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "0.1.0"
            edition = "2024"

            [dependencies]
            core = { path = "../core", version = "0.3" }
        "#},
    );
    write_file(root.path(), "crates/app/src/lib.rs", "");
    write_file(
        root.path(),
        ".changeset/core-minor.md",
        indoc! {"
            ---
            core: minor
            ---

            Add a new parser API.
        "},
    );
    common::init(root.path());
    common::commit_all(root.path(), "initial workspace");
    root
}

#[test]
fn version_rewrites_out_of_range_cargo_dependent_bumps_patch_and_writes_changelog() {
    let root = setup_cargo_workspace();
    let output = common::verctl()
        .current_dir(root.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let core_toml = fs::read_to_string(root.path().join("crates/core/Cargo.toml")).unwrap();
    assert!(core_toml.contains(r#"version = "0.4.0""#), "{core_toml}");

    let app_toml = fs::read_to_string(root.path().join("crates/app/Cargo.toml")).unwrap();
    assert!(app_toml.contains(r#"version = "0.1.1""#), "{app_toml}");
    assert!(
        app_toml.contains(r#"core = { path = "../core", version = "0.4" }"#),
        "{app_toml}"
    );

    let app_changelog = fs::read_to_string(root.path().join("crates/app/CHANGELOG.md")).unwrap();
    assert_eq!(
        app_changelog,
        indoc! {"
            # Changelog

            ## app 0.1.1

            - Updated dependencies:
              - core@0.4.0
        "}
    );
}

#[test]
fn version_content_check_accepts_rewritten_dependent_and_refuses_unexplained_edit() {
    let root = setup_cargo_workspace();
    common::git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    let base = common::git(root.path(), &["rev-parse", "HEAD"]);
    common::git(
        root.path(),
        &["update-ref", "refs/remotes/origin/main", &base],
    );
    common::git(root.path(), &["checkout", "-b", "verctl/release/main"]);

    let version_out = common::verctl()
        .current_dir(root.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        version_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&version_out.stderr)
    );
    common::commit_all(root.path(), "chore(release): version packages");

    let check_ok = run_check_versions(root.path());
    assert!(
        check_ok.status.success(),
        "expected check versions to accept rewritten dependent; stderr: {}",
        String::from_utf8_lossy(&check_ok.stderr)
    );

    let app_path = root.path().join("crates/app/Cargo.toml");
    let tampered = fs::read_to_string(&app_path)
        .unwrap()
        .replace(r#"version = "0.4""#, r#"version = "0.9""#);
    fs::write(&app_path, tampered).unwrap();

    let check_bad = run_check_versions(root.path());
    assert!(
        !check_bad.status.success(),
        "expected check versions to reject tampered dependent requirement"
    );
    let stderr = String::from_utf8_lossy(&check_bad.stderr);
    assert!(stderr.contains("crates/app/Cargo.toml"), "{stderr}");
}

#[test]
fn version_rewrites_explicit_npm_range_and_leaves_workspace_star_alone() {
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: core
                path: packages/core/package.json
              - name: util
                path: packages/util/package.json
              - name: app
                path: packages/app/package.json
        "},
    );
    write_file(
        root.path(),
        "packages/core/package.json",
        indoc! {r#"
            {
              "name": "core",
              "version": "1.2.0"
            }
        "#},
    );
    write_file(
        root.path(),
        "packages/util/package.json",
        indoc! {r#"
            {
              "name": "util",
              "version": "1.0.0"
            }
        "#},
    );
    write_file(
        root.path(),
        "packages/app/package.json",
        indoc! {r#"
            {
              "name": "app",
              "version": "1.0.0",
              "dependencies": {
                "core": "workspace:^1.2.0",
                "util": "workspace:*"
              }
            }
        "#},
    );
    write_file(
        root.path(),
        ".changeset/major.md",
        indoc! {"
            ---
            core: major
            util: major
            ---

            Breaking update.
        "},
    );
    common::init(root.path());
    common::commit_all(root.path(), "init js workspace");

    let output = common::verctl()
        .current_dir(root.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let app_json = fs::read_to_string(root.path().join("packages/app/package.json")).unwrap();
    assert!(app_json.contains(r#""version": "1.0.1""#), "{app_json}");
    assert!(
        app_json.contains(r#""core": "workspace:^2.0.0""#),
        "{app_json}"
    );
    assert!(app_json.contains(r#""util": "workspace:*""#), "{app_json}");

    let app_changelog = fs::read_to_string(root.path().join("packages/app/CHANGELOG.md")).unwrap();
    assert_eq!(
        app_changelog,
        indoc! {"
            # Changelog

            ## app 1.0.1

            - Updated dependencies:
              - core@2.0.0
        "}
    );
}

#[test]
fn version_dry_run_previews_dependent_patch_bump_and_changelog_without_writing() {
    let root = setup_cargo_workspace();
    let output = common::verctl()
        .current_dir(root.path())
        .args(["version", "--dry-run", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let changelog = report["changelog"].as_str().unwrap_or_default();
    assert!(changelog.contains("## app 0.1.1"), "{changelog}");
    assert!(changelog.contains("- core@0.4.0"), "{changelog}");

    let app_toml = fs::read_to_string(root.path().join("crates/app/Cargo.toml")).unwrap();
    assert!(
        app_toml.contains(r#"version = "0.1.0""#),
        "dry run must not mutate app/Cargo.toml: {app_toml}"
    );
    assert!(
        app_toml.contains(r#"core = { path = "../core", version = "0.3" }"#),
        "dry run must not rewrite requirement: {app_toml}"
    );
}

#[test]
fn unreleased_zero_dependent_rewrites_requirement_without_bumping_version() {
    let root = setup_cargo_workspace();
    write_file(
        root.path(),
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "0.0.0"
            edition = "2024"

            [dependencies]
            core = { path = "../core", version = "0.3" }
        "#},
    );
    common::commit_all(root.path(), "set app to 0.0.0");
    common::git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    let base = common::git(root.path(), &["rev-parse", "HEAD"]);
    common::git(
        root.path(),
        &["update-ref", "refs/remotes/origin/main", &base],
    );
    common::git(root.path(), &["checkout", "-b", "verctl/release/main"]);

    let output = common::verctl()
        .current_dir(root.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let app_toml = fs::read_to_string(root.path().join("crates/app/Cargo.toml")).unwrap();
    assert!(app_toml.contains(r#"version = "0.0.0""#), "{app_toml}");
    assert!(
        app_toml.contains(r#"core = { path = "../core", version = "0.4" }"#),
        "{app_toml}"
    );
    assert!(
        !root.path().join("crates/app/CHANGELOG.md").exists(),
        "unreleased 0.0.0 dependent must not get a CHANGELOG"
    );

    common::commit_all(root.path(), "chore(release): version packages");
    let check_out = run_check_versions(root.path());
    assert!(
        check_out.status.success(),
        "expected check versions to accept 0.0.0 dependent rewrite; stderr: {}",
        String::from_utf8_lossy(&check_out.stderr)
    );
}

fn run_check_versions(root: &Path) -> Output {
    let mut command = common::verctl();
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|key| key == "CI" || key.starts_with("GITHUB_"))
        {
            command.env_remove(key);
        }
    }
    command
        .current_dir(root)
        .args(["check", "versions"])
        .output()
        .unwrap()
}
