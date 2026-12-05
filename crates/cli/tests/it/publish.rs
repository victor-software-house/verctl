//! `publish --dry-run` prints the stock plan and writes nothing.
//!
//! Each `dry_run_*` fixture is a repository at the tip of `main`, read
//! against a GitHub with no tag and no Release and a crates.io index that
//! lists nothing, as a dry run reads what a release reads.
//! It sets `release_checks: []`, because the release proof would reach
//! crates.io.

use std::path::Path;

use indoc::{formatdoc, indoc};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::mocks::github_not_found;
use crate::common::{self, Root, SnapshotScope, Suite, TestRepo, off_actions};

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

#[test]
fn publish_without_changelog_section_fails() {
    let suite = Suite::new("publish-missing-changelog");
    let root = suite.scenario("missing");
    let _ = common::write_config(
        &root,
        indoc! {"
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
    let output = common::verctl()
        .current_dir(root.path())
        .args(["release", "--color", "never"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: release needs a changelog section for each version (the Version PR writes
    these): demo@0.0.1 (./CHANGELOG.md)
    ");
}

#[test]
fn publish_with_matching_changelog_asks_for_token() {
    let suite = Suite::new("publish-asks-for-token");
    let root = suite.scenario("token");
    let _ = common::write_config(
        &root,
        indoc! {"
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
    root.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.0.1

            - First.
        "},
    );
    common::on_default_branch(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args(["release", "--color", "never"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: this command needs GITHUB_TOKEN or GH_TOKEN (Actions sets GITHUB_TOKEN;
    locally export the same token, since verctl does not read `gh` logins)
    ");
}

/// Both token variables set fail the run before it reads any file, and the
/// error shows neither token. The directory contains no `.ctl/ver.yaml`, so a
/// run that got as far as the config would fail on that instead.
#[test]
fn both_registry_tokens_fail_before_any_work() {
    let suite = Suite::new("publish-both-tokens");
    let root = suite.scenario("both");
    let output = common::verctl()
        .current_dir(root.path())
        .env("VERCTL_REGISTRY_TOKEN", "from-secret")
        .env("VERCTL_TRUSTED_PUBLISHING_TOKEN", "from-trusted")
        .args(["release", "--color", "never"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: VERCTL_REGISTRY_TOKEN and VERCTL_TRUSTED_PUBLISHING_TOKEN are both set: use
    OIDC trusted publishing for crates.io in CI, or set only VERCTL_REGISTRY_TOKEN
    locally or for a non-crates.io registry
    ");
}

/// A token variable name a shell could not export is a usage error, from the
/// flag or from its variable.
#[test]
fn a_registry_token_variable_that_is_no_name_is_a_usage_error() {
    let suite = Suite::new("publish-invalid-token-env");
    let root = suite.scenario("env");
    let mut outputs = Vec::new();
    for (label, args, env) in [
        (
            "flag",
            ["release", "--registry-token-env", "1TOKEN"].as_slice(),
            None,
        ),
        (
            "env",
            ["release"].as_slice(),
            Some(("VERCTL_REGISTRY_TOKEN_ENV", "CARGO-TOKEN")),
        ),
    ] {
        let mut command = common::verctl();
        command
            .current_dir(root.path())
            .env("VERCTL_REGISTRY_TOKEN", "t0ken")
            .args(args);
        if let Some((key, value)) = env {
            command.env(key, value);
        }
        let output = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
        outputs.push(format!("{label}: {}", stderr.trim()));
    }
    insta::assert_snapshot!(outputs.join("\n"), @r#"
    flag: ver: invalid value '1TOKEN' for '--registry-token-env <REGISTRY_TOKEN_ENV>':
    "1TOKEN" is not a variable name: use letters, digits, and underscores, and start
    with a letter or an underscore

    For more information, try '--help'.
    env: ver: invalid value 'CARGO-TOKEN' for '--registry-token-env
    <REGISTRY_TOKEN_ENV>': "CARGO-TOKEN" is not a variable name: use letters,
    digits, and underscores, and start with a letter or an underscore

    For more information, try '--help'.
    "#);
}

/// A crate that adopts the release workflow at `0.0.0` has nothing to
/// release. The GitHub API address is closed, so any lookup there for the
/// package would fail the plan. Only the crates.io index is read, from a
/// recorded one with no crate.
#[tokio::test]
async fn a_package_at_0_0_0_plans_nothing() {
    let suite = Suite::new("publish-zero-plans-nothing");
    let index = MockServer::start().await;
    let repo = TestRepo::init(suite.scenario("zero"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
        "#},
    );
    repo.commit("chore: adopt");
    let github_output = repo.path().join("github-output");
    let output = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .arg("status")
        .arg("--github-output")
        .arg(&github_output)
        .args(["--crates-io-index", &index.uri()])
        .args(["--format", "json"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["unreleased"], serde_json::json!([]));
    let written = repo.root().read("github-output");
    assert!(written.contains("pending=false"), "{written}");
}

/// `publish` requires no changelog section of a package at `0.0.0`, and goes on
/// to the token check.
#[test]
fn publish_asks_no_changelog_of_a_package_at_0_0_0() {
    let suite = Suite::new("publish-zero-no-changelog");
    let root = suite.scenario("zero");
    let _ = common::write_config(
        &root,
        indoc! {"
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
    common::on_default_branch(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args(["release", "--color", "never"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: this command needs GITHUB_TOKEN or GH_TOKEN (Actions sets GITHUB_TOKEN;
    locally export the same token, since verctl does not read `gh` logins)
    ");
}

/// A crate at 0.0.1 with its changelog section, committed as the tip of
/// `main` with an `origin` whose `main` is that commit.
fn released_crate<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.1"
        "#},
    );
    repo.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.0.1

            - First.
        "},
    );
    repo.file(".github/workflows/ci.yml", "on: push\n");
    common::on_default_branch(repo.root());
    repo
}

/// `publish` with no token, so a run that gets past every proof stops at the
/// token check, before any publisher, tag, or Release call.
fn publish_without_token(root: &Path, env: &[(&str, &str)]) -> String {
    let output = common::verctl()
        .current_dir(root)
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .envs(env.iter().copied())
        .args(["release", "--color", "never"])
        .output()
        .unwrap_or_else(|error| panic!("spawn verctl: {error}"));
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success(), "{stderr}");
    stderr
}

/// Retrying a release commit is refused before any token is needed when a
/// workflow changed on `main`. The variable lets it go on.
#[test]
fn a_changed_workflow_refuses_before_any_publish() {
    let suite = Suite::new("publish-changed-workflow");
    let repo = released_crate(&suite, "workflow");
    let release = repo.git(&["rev-parse", "HEAD"]);
    repo.file(".github/workflows/ci.yml", "on: [push, pull_request]\n");
    let tip = repo.commit("ci: run on pull requests");
    repo.git(&["update-ref", "refs/remotes/origin/main", &tip]);
    repo.git(&["checkout", "-q", "--detach", &release]);

    let _guard = SnapshotScope::new()
        .literal(&release, "<release>")
        .literal(&tip, "<tip>")
        .literal(&release[..7], "<release-short>")
        .literal(&tip[..7], "<tip-short>")
        .bind_to_scope();
    let stderr = publish_without_token(repo.path(), &[]);
    insta::assert_snapshot!(stderr, @"
    ver: release refuses this commit: .github/workflows/ at HEAD
    <release> differs from the default branch at
    <tip>; pass --allow-workflow-change to
    release anyway
    ");

    let stderr = publish_without_token(repo.path(), &[("VERCTL_ALLOW_WORKFLOW_CHANGE", "true")]);
    insta::assert_snapshot!(stderr, @"
    ver: this command needs GITHUB_TOKEN or GH_TOKEN (Actions sets GITHUB_TOKEN;
    locally export the same token, since verctl does not read `gh` logins)
    ");
}

/// A commit `main` does not contain refuses before any token is needed, and
/// the variable lets it go on.
#[test]
fn a_commit_off_the_default_branch_refuses_before_any_publish() {
    let suite = Suite::new("publish-off-default-branch");
    let repo = released_crate(&suite, "off");
    let main_sha = repo.git(&["rev-parse", "HEAD"]);
    repo.file("README", "ahead\n");
    let head_sha = repo.commit("docs: ahead of main");

    let _guard = SnapshotScope::new()
        .literal(&head_sha, "<head>")
        .literal(&main_sha, "<main>")
        .literal(&head_sha[..7], "<head-short>")
        .literal(&main_sha[..7], "<main-short>")
        .bind_to_scope();
    let stderr = publish_without_token(repo.path(), &[]);
    insta::assert_snapshot!(stderr, @"
    ver: release refuses this commit: HEAD <head>
    is not an ancestor of the default branch at
    <main>; pass --allow-off-default-branch to
    release anyway
    ");

    let stderr = publish_without_token(repo.path(), &[("VERCTL_ALLOW_OFF_DEFAULT_BRANCH", "true")]);
    insta::assert_snapshot!(stderr, @"
    ver: this command needs GITHUB_TOKEN or GH_TOKEN (Actions sets GITHUB_TOKEN;
    locally export the same token, since verctl does not read `gh` logins)
    ");
}

/// The completeness lookup inside `release` queries the registry with the token
/// `release` has, under the variable `--registry-token-env` names.
/// The declared `query` lists the version only for that token, and GitHub has
/// the tag and the Release.
/// A lookup that went without the token would find the release incomplete and
/// go on to publish.
#[tokio::test]
async fn the_completeness_lookup_asks_the_registry_with_the_token() {
    let suite = Suite::new("publish-completeness-token");
    let root = suite.scenario("token");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
                query: ["sh", "-c", 'test "$REGISTRY_TOKEN" = t0ken && echo 0.0.1']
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
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.0.1

            - First.
        "},
    );
    common::on_default_branch(&root);
    let head = common::git(root.path(), &["rev-parse", "HEAD"]);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.0.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": "refs/tags/v0.0.1",
            "node_id": "R",
            "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v0.0.1",
            "object": {
                "type": "commit",
                "sha": head,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{head}")
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.0.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "html_url": "https://github.com/acme/demo/releases/tag/v0.0.1",
            "tag_name": "v0.0.1",
            "draft": false,
            "assets": []
        })))
        .mount(&server)
        .await;
    let output = off_actions()
        .current_dir(root.path())
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", server.uri())
        .env("VERCTL_REGISTRY_TOKEN", "t0ken")
        .args([
            "release",
            "--registry-token-env",
            "REGISTRY_TOKEN",
            "--color",
            "never",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nothing to release"), "{stdout}");
}
