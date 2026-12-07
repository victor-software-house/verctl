use indoc::{formatdoc, indoc};
use wiremock::MockServer;

use super::{publish_stdout, publish_stdout_at, write_changelog};
use crate::common;
use crate::common::Suite;

/// A new package at `0.0.0` beside a released one is left out, so the shared
/// `v{version}` tag still names one version.
#[tokio::test]
async fn dry_run_leaves_out_a_package_at_0_0_0() {
    let suite = Suite::new("publish-dry-run-skip-zero");
    let index = MockServer::start().await;
    let root = suite.scenario("skip");
    let _ = common::write_config(
        &root,
        indoc! {"
            release_checks: []
            packages:
              - name: demo
                path: Cargo.toml
              - name: extra
                path: extra/Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    root.file(
        "extra/Cargo.toml",
        indoc! {r#"
            [package]
            name = "extra"
            version = "0.0.0"
        "#},
    );
    write_changelog(&root, &[("demo", "1.0.0")]);
    let expected = formatdoc! {"
        ┌──────┬─────────┬───────┐
        │ name ┆ version ┆ via   │
        ╞══════╪═════════╪═══════╡
        │ demo ┆ 1.0.0   ┆ cargo │
        └──────┴─────────┴───────┘

        release  would create v1.0.0
        dry-run  nothing published
    "};
    assert_eq!(publish_stdout_at(&root, &index.uri()).await, expected);
}

/// A dry run matches `publish`: a repository whose only package is at
/// `0.0.0`, and that crates.io lacks, has nothing to release. The index it
/// reads is a recorded one, with no crate.
#[tokio::test]
async fn dry_run_of_a_package_at_0_0_0_has_nothing_to_release() {
    let suite = Suite::new("publish-dry-run-only-zero");
    let index = MockServer::start().await;
    let root = suite.scenario("zero");
    let _ = common::write_config(
        &root,
        indoc! {"
            release_checks: []
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
        "#},
    );
    let stdout = publish_stdout_at(&root, &index.uri()).await;
    assert!(stdout.contains("nothing to release"), "{stdout}");
}

/// A `VERSION` package before its first release has no file yet. The missing
/// file reads as `0.0.0`, so there is nothing to release and no missing-file
/// error.
#[tokio::test]
async fn dry_run_of_a_missing_version_file_has_nothing_to_release() {
    let suite = Suite::new("publish-dry-run-missing-version");
    let root = suite.scenario("missing");
    let _ = common::write_config(
        &root,
        indoc! {"
            release_checks: []
            packages:
              - name: templates
                path: VERSION
        "},
    );
    let stdout = publish_stdout(&root).await;
    assert!(stdout.contains("nothing to release"), "{stdout}");
}

/// When `publish` cannot read a version file, it fails and names the package,
/// as `version` does.
#[test]
fn dry_run_names_the_package_whose_version_it_cannot_read() {
    let suite = Suite::new("publish-dry-run-bad-version");
    let root = suite.scenario("bad");
    let _ = common::write_config(
        &root,
        indoc! {"
            release_checks: []
            packages:
              - name: templates
                path: VERSION
        "},
    );
    root.file(
        "VERSION",
        indoc! {"
            1.2.3
            notes
        "},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .args(["release", "--dry-run", "--color", "never"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @r#"
    ver: package templates: ./VERSION: contains "1.2.3\nnotes\n", not one version
    and a newline
    "#);
}

#[test]
fn dry_run_refuses_differing_versions_without_name() {
    let suite = Suite::new("publish-dry-run-differing-versions");
    let root = suite.scenario("differ");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            release_checks: []
            packages:
              - name: demo
                path: Cargo.toml
              - name: "@org/pkg"
                path: package.json
                registry: github
        "#},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.1"
        "#},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "@org/pkg", "version": "0.0.2" }
        "#},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .args(["release", "--dry-run", "--color", "never"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @r#"
    ver: tags.template "v{version}" has no {name}, so it can only name one tag, but
    this release has more than one version: demo@0.0.1, @org/pkg@0.0.2
    "#);
}
