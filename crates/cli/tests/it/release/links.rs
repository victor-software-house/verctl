use indoc::indoc;
use verctl::release;

use crate::common;
use crate::common::{SnapshotScope, Suite, TestRepo};

#[test]
fn local_prepare_writes_changelog_and_consumes() {
    let suite = Suite::new("release-local-prepare");
    let root = suite.scenario("local");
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
            version = "1.0.0"
        "#},
    );
    let frag = root.file(
        ".changeset/bump.md",
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !frag.exists(),
        "version consumes fragments after writing CHANGELOG"
    );
    assert_eq!(
        root.read("CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 1.0.1 - 2026-12-05

            - Patch.
        "}
    );
}

/// A squash-merged fragment links its pull request, and one pushed straight
/// to the branch links its commit.
#[test]
fn prepare_links_the_pull_request_or_commit_that_added_each_fragment() {
    let suite = Suite::new("release-changelog-links");
    let repo = TestRepo::init(suite.scenario("links"));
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
            version = "1.0.0"
        "#},
    );
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    repo.file(
        ".changeset/parser.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix the parser
        "},
    );
    repo.commit("fix: the parser (#12)");
    repo.file(
        ".changeset/direct.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix the reader
        "},
    );
    let direct = repo.commit("fix: the reader");
    let output = common::verctl()
        .current_dir(repo.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args(["bump", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .literal(&direct, "<direct>")
        .literal(&direct[..7], "<short>")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(repo.root().read("CHANGELOG.md"), @"
    # Changelog

    ## demo [1.0.1](https://github.com/acme/demo/compare/v1.0.0...v1.0.1) - 2026-12-05

    - Fix the reader ([`<short>`](https://github.com/acme/demo/commit/<direct>)).
    - Fix the parser ([#12](https://github.com/acme/demo/pull/12)).
    ");
}

#[test]
fn changelog_links_honor_github_server_url() {
    let suite = Suite::new("release-changelog-server-url");
    let repo = TestRepo::init(suite.scenario("server-url"));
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
            version = "1.0.0"
        "#},
    );
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.example.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    repo.file(
        ".changeset/parser.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix the parser
        "},
    );
    repo.commit("fix: the parser (#12)");
    let output = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_SERVER_URL", "https://github.example.com/")
        .args(["bump", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = repo.root().read("CHANGELOG.md");
    assert!(
        log.contains("- Fix the parser ([#12](https://github.example.com/acme/demo/pull/12))."),
        "{log}"
    );
}
