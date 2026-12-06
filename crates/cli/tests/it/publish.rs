//! `publish --dry-run` prints the stock plan and writes nothing.
//!
//! Each `dry_run_*` fixture is a repository at the tip of `main`, read
//! against a GitHub with no tag and no Release and a crates.io index that
//! lists nothing, as a dry run reads what a release reads.
//! It sets `release_checks: []`, because the release proof would reach
//! crates.io.

mod guards;

use indoc::{formatdoc, indoc};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;
use crate::common::mocks::github_not_found;
use crate::common::{Root, Suite, off_actions};

/// A GitHub with no tag and no Release: each tag and Release lookup is a
/// 404 that GitHub words, and the list of Releases is empty.
async fn empty_github() -> MockServer {
    let server = MockServer::start().await;
    for lookup in [
        "^/repos/acme/demo/git/ref/tags/.+",
        "^/repos/acme/demo/releases/tags/.+",
    ] {
        Mock::given(method("GET"))
            .and(path_regex(lookup))
            .respond_with(github_not_found())
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    server
}

/// A `CHANGELOG.md` at `root` with a section for each of `releases`, as
/// `(name, version)`.
fn write_changelog(root: &Root<'_>, releases: &[(&str, &str)]) {
    let sections: String = releases
        .iter()
        .map(|(name, version)| {
            formatdoc! {"
                ## {name} {version}

                - First.

            "}
        })
        .collect();
    root.file(
        "CHANGELOG.md",
        formatdoc! {"
            # Changelog

            {sections}"},
    );
}

/// The dry run's stdout, reading a crates.io index that lists nothing.
async fn publish_stdout(root: &Root<'_>) -> String {
    let index = MockServer::start().await;
    publish_stdout_at(root, &index.uri()).await
}

/// The dry run's stdout in `root`, committed as the tip of `main`, reading
/// the crates.io index at `index`.
async fn publish_stdout_at(root: &Root<'_>, index: &str) -> String {
    common::on_default_branch(root);
    let github = empty_github().await;
    let output = off_actions()
        .current_dir(root.path())
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", github.uri())
        .args([
            "release",
            "--dry-run",
            "--format",
            "pretty",
            "--color",
            "never",
        ])
        .args(["--crates-io-index", index])
        .output()
        .unwrap_or_else(|error| panic!("spawn verctl: {error}"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[tokio::test]
async fn dry_run_lists_one_cargo_crate() {
    let suite = Suite::new("publish-dry-run-one-crate");
    let root = suite.scenario("one");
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
            version = "0.0.1"
        "#},
    );
    write_changelog(&root, &[("demo", "0.0.1")]);
    let expected = formatdoc! {"
        ┌──────┬─────────┬───────┐
        │ name ┆ version ┆ via   │
        ╞══════╪═════════╪═══════╡
        │ demo ┆ 0.0.1   ┆ cargo │
        └──────┴─────────┴───────┘

        release  would create v0.0.1
        dry-run  nothing published
    "};
    assert_eq!(publish_stdout(&root).await, expected);
}

/// A package at a virtual workspace manifest publishes each member that
/// publishes, dependencies first, and leaves out `publish = false`.
#[tokio::test]
async fn dry_run_lists_workspace_members_in_publish_order() {
    let suite = Suite::new("publish-dry-run-workspace");
    let root = suite.scenario("ws");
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
            [workspace]
            resolver = "3"
            members = ["app", "core", "xtask"]

            [workspace.package]
            version = "0.0.2"
            edition = "2024"
        "#},
    );
    root.file(
        "app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-app"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { version = "=0.0.2", path = "../core" }
        "#},
    );
    root.file("app/src/main.rs", "fn main() {}");
    root.file(
        "core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-core"
            version.workspace = true
            edition.workspace = true
        "#},
    );
    root.file("core/src/lib.rs", "");
    root.file(
        "xtask/Cargo.toml",
        indoc! {r#"
            [package]
            name = "xtask"
            version = "0.1.0"
            edition.workspace = true
            publish = false
        "#},
    );
    root.file("xtask/src/main.rs", "fn main() {}");
    write_changelog(&root, &[("demo", "0.0.2")]);
    let expected = formatdoc! {"
        ┌───────────┬─────────┬───────┐
        │ name      ┆ version ┆ via   │
        ╞═══════════╪═════════╪═══════╡
        │ demo-core ┆ 0.0.2   ┆ cargo │
        │ demo-app  ┆ 0.0.2   ┆ cargo │
        └───────────┴─────────┴───────┘

        release  would create v0.0.2
        dry-run  nothing published
    "};
    assert_eq!(publish_stdout(&root).await, expected);
}

/// A private binary with `publish = false` releases on GitHub only.
#[tokio::test]
async fn dry_run_lists_a_release_only_package() {
    let suite = Suite::new("publish-dry-run-release-only");
    let root = suite.scenario("only");
    let _ = common::write_config(
        &root,
        indoc! {"
            release_checks: []
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.1"
            publish = false
        "#},
    );
    write_changelog(&root, &[("demo", "0.0.1")]);
    let expected = formatdoc! {"
        ┌──────┬─────────┬──────────────┐
        │ name ┆ version ┆ via          │
        ╞══════╪═════════╪══════════════╡
        │ demo ┆ 0.0.1   ┆ release only │
        └──────┴─────────┴──────────────┘

        release  would create v0.0.1
        dry-run  nothing published
    "};
    assert_eq!(publish_stdout(&root).await, expected);
}

/// A cargo option that differs from its default shows beside the publisher.
#[tokio::test]
async fn dry_run_lists_a_crate_that_skips_the_verify_build() {
    let suite = Suite::new("publish-dry-run-no-verify");
    let root = suite.scenario("no-verify");
    let _ = common::write_config(
        &root,
        indoc! {"
            release_checks: []
            packages:
              - name: demo
                path: Cargo.toml
                publish:
                  verify: false
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.1"
        "#},
    );
    write_changelog(&root, &[("demo", "0.0.1")]);
    let expected = formatdoc! {"
        ┌──────┬─────────┬──────────────────┐
        │ name ┆ version ┆ via              │
        ╞══════╪═════════╪══════════════════╡
        │ demo ┆ 0.0.1   ┆ cargo, no verify │
        └──────┴─────────┴──────────────────┘

        release  would create v0.0.1
        dry-run  nothing published
    "};
    assert_eq!(publish_stdout(&root).await, expected);
}

/// A manifest that opts out of publishing releases on GitHub only, with no
/// `publisher: none` in `.ctl/ver.yaml`.
#[tokio::test]
async fn dry_run_releases_a_private_crate_on_github_only() {
    let suite = Suite::new("publish-dry-run-private-crate");
    let root = suite.scenario("private");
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
            version = "0.0.1"
            publish = false
        "#},
    );
    write_changelog(&root, &[("demo", "0.0.1")]);
    let expected = formatdoc! {"
        ┌──────┬─────────┬──────────────┐
        │ name ┆ version ┆ via          │
        ╞══════╪═════════╪══════════════╡
        │ demo ┆ 0.0.1   ┆ release only │
        └──────┴─────────┴──────────────┘

        release  would create v0.0.1
        dry-run  nothing published
    "};
    assert_eq!(publish_stdout(&root).await, expected);
}

#[tokio::test]
async fn dry_run_lists_many_packages() {
    let suite = Suite::new("publish-dry-run-many");
    let root = suite.scenario("many");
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
                query: []

            tags:
              template: "{name}@{version}"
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
    write_changelog(&root, &[("demo", "0.0.1"), ("@org/pkg", "0.0.2")]);
    let expected = formatdoc! {"
        ┌──────────┬─────────┬────────────┐
        │ name     ┆ version ┆ via        │
        ╞══════════╪═════════╪════════════╡
        │ demo     ┆ 0.0.1   ┆ cargo      │
        │ @org/pkg ┆ 0.0.2   ┆ bun github │
        └──────────┴─────────┴────────────┘

        release  would create demo@0.0.1
        release  would create @org/pkg@0.0.2
        dry-run  nothing published
    "};
    assert_eq!(publish_stdout(&root).await, expected);
}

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
