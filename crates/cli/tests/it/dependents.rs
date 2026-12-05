//! End-to-end tests for rewriting out-of-range workspace dependency
//! requirements during `verctl version` and verifying them in `verctl check
//! versions` (`VER-105`).

use std::env;
use std::path::Path;
use std::process::Output;

use indoc::indoc;
use serde_json::{Value, json};

use crate::common::{self, Suite, TestRepo};

fn setup_cargo_workspace<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: core
                path: crates/core/Cargo.toml
              - name: app
                path: crates/app/Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "2"
            members = ["crates/core", "crates/app"]
        "#},
    )
    .file(
        "crates/core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "core"
            version = "0.3.2"
            edition = "2024"
        "#},
    )
    .file("crates/core/src/lib.rs", "")
    .file(
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "0.1.0"
            edition = "2024"

            [dependencies]
            core = { path = "../core", version = "0.3" }
        "#},
    )
    .file("crates/app/src/lib.rs", "")
    .file(
        ".changeset/core-minor.md",
        indoc! {"
            ---
            core: minor
            ---

            Add a new parser API.
        "},
    );
    repo.commit("initial workspace");
    repo
}

#[test]
fn version_rewrites_out_of_range_cargo_dependent_bumps_patch_and_writes_changelog() {
    let suite = Suite::new("dependents-cargo-rewrite");
    let repo = setup_cargo_workspace(&suite, "workspace");
    let output = common::verctl()
        .current_dir(repo.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(
        repo.root().read("crates/core/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "core"
            version = "0.4.0"
            edition = "2024"
        "#}
    );
    assert_eq!(
        repo.root().read("crates/app/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "app"
            version = "0.1.1"
            edition = "2024"

            [dependencies]
            core = { path = "../core", version = "0.4" }
        "#}
    );
    assert_eq!(
        repo.root().read("crates/app/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## app 0.1.1 - 2026-12-05

            - Updated dependencies:
              - core@0.4.0
        "}
    );
}

#[test]
fn version_content_check_accepts_rewritten_dependent_and_refuses_unexplained_edit() {
    let suite = Suite::new("dependents-content-check");
    let repo = setup_cargo_workspace(&suite, "workspace");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
    repo.git(&["checkout", "-b", "verctl/release/main"]);

    let version_out = common::verctl()
        .current_dir(repo.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        version_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&version_out.stderr)
    );
    repo.commit("chore(release): version packages");

    let check_ok = run_check_versions(repo.path());
    assert!(
        check_ok.status.success(),
        "expected check versions to accept rewritten dependent; stderr: {}",
        String::from_utf8_lossy(&check_ok.stderr)
    );

    let tampered = repo
        .root()
        .read("crates/app/Cargo.toml")
        .replace(r#"version = "0.4""#, r#"version = "0.9""#);
    repo.file("crates/app/Cargo.toml", tampered);

    let check_bad = run_check_versions(repo.path());
    assert!(
        !check_bad.status.success(),
        "expected check versions to reject tampered dependent requirement"
    );
    let stderr = String::from_utf8_lossy(&check_bad.stderr);
    assert!(stderr.contains("crates/app/Cargo.toml"), "{stderr}");
}

#[test]
fn version_rewrites_explicit_npm_range_and_leaves_workspace_star_alone() {
    let suite = Suite::new("dependents-npm-rewrite");
    let repo = TestRepo::init(suite.scenario("workspace"));
    let _ = common::write_config(
        repo.root(),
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
    repo.file(
        "packages/core/package.json",
        indoc! {r#"
            {
              "name": "core",
              "version": "1.2.0"
            }
        "#},
    )
    .file(
        "packages/util/package.json",
        indoc! {r#"
            {
              "name": "util",
              "version": "1.0.0"
            }
        "#},
    )
    .file(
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
    )
    .file(
        ".changeset/major.md",
        indoc! {"
            ---
            core: major
            util: major
            ---

            Breaking update.
        "},
    );
    repo.commit("init js workspace");

    let output = common::verctl()
        .current_dir(repo.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let app_json: Value = serde_json::from_str(&repo.root().read("packages/app/package.json"))
        .expect("parse packages/app/package.json");
    assert_eq!(
        app_json,
        json!({
            "name": "app",
            "version": "1.0.1",
            "dependencies": {
                "core": "workspace:^2.0.0",
                "util": "workspace:*"
            }
        })
    );
    assert_eq!(
        repo.root().read("packages/app/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## app 1.0.1 - 2026-12-05

            - Updated dependencies:
              - core@2.0.0
        "}
    );
}

#[test]
fn version_dry_run_previews_dependent_patch_bump_and_changelog_without_writing() {
    let suite = Suite::new("dependents-dry-run");
    let repo = setup_cargo_workspace(&suite, "workspace");
    let output = common::verctl()
        .current_dir(repo.path())
        .args(["version", "--dry-run", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let changelog = report["changelog"].as_str().unwrap_or_default();
    assert!(
        changelog.contains(indoc! {"
            ## app 0.1.1 - 2026-12-05

            - Updated dependencies:
              - core@0.4.0
        "}),
        "{changelog}"
    );
    assert_eq!(
        repo.root().read("crates/app/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "app"
            version = "0.1.0"
            edition = "2024"

            [dependencies]
            core = { path = "../core", version = "0.3" }
        "#},
        "dry run must not mutate app/Cargo.toml"
    );
}

#[test]
fn unreleased_zero_dependent_rewrites_requirement_without_bumping_version() {
    let suite = Suite::new("dependents-zero-version");
    let repo = setup_cargo_workspace(&suite, "workspace");
    repo.file(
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
    repo.commit("set app to 0.0.0");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
    repo.git(&["checkout", "-b", "verctl/release/main"]);

    let output = common::verctl()
        .current_dir(repo.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(
        repo.root().read("crates/app/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "app"
            version = "0.0.0"
            edition = "2024"

            [dependencies]
            core = { path = "../core", version = "0.4" }
        "#}
    );
    assert!(
        !repo.root().exists("crates/app/CHANGELOG.md"),
        "unreleased 0.0.0 dependent must not get a CHANGELOG"
    );

    repo.commit("chore(release): version packages");
    let check_out = run_check_versions(repo.path());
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
