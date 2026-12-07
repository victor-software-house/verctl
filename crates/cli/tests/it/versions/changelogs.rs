use indoc::{formatdoc, indoc};

use super::branches::repo_with_next;
use super::{
    check_cmd, repo_with_origin_main, run, track_origin_main, write_changelog, write_crate,
};
use crate::common;
use crate::common::{Root, Suite, TestRepo};

fn write_fragment(root: &Root<'_>, name: &str, packages: &str) {
    root.file(
        format!(".changeset/{name}"),
        formatdoc! {"
            ---
            {packages}
            ---

            Change.
        "},
    );
}

/// Only the Version PR writes a CHANGELOG section for a version.
#[test]
fn a_pull_request_that_adds_a_changelog_section_fails() {
    let suite = Suite::new("versions-changelog-add");
    let repo = repo_with_origin_main(&suite, "add", "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Fix.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    insta::assert_snapshot!(text, @"
    ver: this pull request makes 1 change(s) only the Version PR may make:
    CHANGELOG.md: adds the section for 1.0.1, which only the Version PR writes
    ");
}

/// A heading whose name is corrected still names the version it named, so
/// the pull request adds no section.
#[test]
fn fixing_a_changelog_heading_typo_passes() {
    let suite = Suite::new("versions-changelog-typo");
    let repo = TestRepo::init(suite.scenario("typo"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## dmeo 1.0.0
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// Merging `main` into `next` brings the section `main` released.
#[test]
fn merging_a_released_changelog_section_into_next_passes() {
    let suite = Suite::new("versions-merge-changelog-next");
    let repo = repo_with_next(&suite, "merge");
    repo.git(&["checkout", "-q", "main"]);
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Fix.
        "},
    );
    let main = repo.commit("changelog 1.0.1");
    repo.git(&["update-ref", "refs/remotes/origin/main", &main]);
    repo.git(&["checkout", "-q", "next"]);
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    let mut cmd = check_cmd(repo.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_BASE_REF", "next");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
}

/// A merge queue run skips the pull request rules, as it skips versions.
#[test]
fn a_merge_queue_run_skips_an_added_changelog_section() {
    let suite = Suite::new("versions-mq-changelog");
    let repo = repo_with_origin_main(&suite, "mq", "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1
        "},
    );
    let event = repo.root().file(
        "event.json",
        r#"{"action":"checks_requested","merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-7-0000000000000000000000000000000000000001","base_ref":"refs/heads/main"}}"#,
    );
    let mut cmd = check_cmd(repo.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
    assert!(text.contains("merge-queue"), "{text}");
}

/// A crate at 1.0.0 that opts out of publishing on `origin/main`.
fn unpublished_crate<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    write_crate(repo.root(), "1.0.0");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
            publish = false
        "#},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    write_crate(repo.root(), "1.0.0");
    repo
}

/// Publishing a package for the first time needs a release of it.
#[test]
fn starting_to_publish_without_a_fragment_fails() {
    let suite = Suite::new("versions-start-publish");
    let repo = unpublished_crate(&suite, "start");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    insta::assert_snapshot!(text, @"
    ver: this pull request makes 1 change(s) only the Version PR may make:
    demo: publishes nothing at the merge-base and publishes now, and no added
    fragment bumps it; add a fragment that bumps demo, so the next Version PR
    releases it under the new setting
    ");
}

#[test]
fn starting_to_publish_with_a_patch_fragment_passes() {
    let suite = Suite::new("versions-start-publish-patch");
    let repo = unpublished_crate(&suite, "start");
    write_fragment(repo.root(), "publish.md", "demo: patch");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// A `none` fragment moves no version, so no release follows it.
#[test]
fn starting_to_publish_with_a_none_fragment_fails() {
    let suite = Suite::new("versions-start-publish-none");
    let repo = unpublished_crate(&suite, "start");
    write_fragment(repo.root(), "publish.md", "demo: none");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(text.contains("add a fragment that bumps demo"), "{text}");
}

#[test]
fn declaring_publisher_none_without_a_fragment_fails() {
    let suite = Suite::new("versions-publisher-none");
    let repo = repo_with_origin_main(&suite, "none", "1.0.0");
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(
        text.contains("demo: publishes at the merge-base and publishes nothing now"),
        "{text}"
    );
}

/// A workspace package publishes its members, so a member that starts to
/// publish changes what the package releases.
#[test]
fn a_workspace_member_that_starts_to_publish_needs_a_fragment() {
    let suite = Suite::new("versions-ws-member-publish");
    let repo = TestRepo::init(suite.scenario("ws"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: tools
                path: Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["a", "b"]
            resolver = "3"

            [workspace.package]
            version = "1.0.0"
            edition = "2024"
        "#},
    );
    let member = |name: &str, extra: &str| {
        repo.file(format!("{name}/src/lib.rs"), "").file(
            format!("{name}/Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version.workspace = true
                edition.workspace = true
                {extra}
            "#},
        );
    };
    member("a", "");
    member("b", "publish = false");
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    member("b", "");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(
        text.contains("tools: publishes a at the merge-base and publishes a, b now"),
        "{text}"
    );
}

/// With no merge-base to compare with, a CHANGELOG's released sections are
/// not additions.
#[test]
fn a_changelog_with_no_origin_passes() {
    let suite = Suite::new("versions-changelog-no-origin");
    let repo = TestRepo::init(suite.scenario("local"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.0
        "},
    );
    repo.commit("init");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// `next` branched from `main`. Then `main` released demo 1.0.1 and turned
/// publishing on. Now `next` merges `main`. The publish change came with that
/// release, and the Version PR consumed its fragment.
#[test]
fn a_released_publish_change_merged_into_next_passes() {
    let suite = Suite::new("versions-merge-publish-next");
    let repo = unpublished_crate(&suite, "merge");
    repo.git(&["checkout", "-q", "--", "."]);
    repo.git(&["checkout", "-q", "-b", "next"]);
    repo.file("next.txt", "next");
    let next = repo.commit("next work");
    repo.git(&["update-ref", "refs/remotes/origin/next", &next]);
    repo.git(&["checkout", "-q", "main"]);
    write_crate(repo.root(), "1.0.1");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Publish.
        "},
    );
    let main = repo.commit("release 1.0.1");
    repo.git(&["update-ref", "refs/remotes/origin/main", &main]);
    repo.git(&["checkout", "-q", "next"]);
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    let mut cmd = check_cmd(repo.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_BASE_REF", "next");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG to a new path without adding a new version
/// section passes `check versions`.
#[test]
fn moving_a_changelog_with_no_new_section_passes() {
    let suite = Suite::new("versions-move-changelog");
    let repo = TestRepo::init(suite.scenario("move"));
    write_crate(repo.root(), "1.0.0");
    let changelog = indoc! {"
        # Changelog

        ## demo 1.0.0

        - Initial release.
    "};
    write_changelog(repo.root(), changelog);
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file("docs/CHANGELOG.md", changelog);
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG while adding a new version section still fails
/// and names the added version.
#[test]
fn moving_a_changelog_while_adding_a_new_section_fails() {
    let suite = Suite::new("versions-move-changelog-add");
    let repo = TestRepo::init(suite.scenario("move"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file(
        "docs/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.0.1

            - Sneaky addition.

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(text.contains("1.0.1"), "{text}");
}

/// Renaming a package and moving its CHANGELOG together keeps every historical
/// section whose body matches the removed CHANGELOG, while still rejecting any
/// newly added section.
#[test]
fn renaming_a_package_and_moving_its_changelog_keeps_unchanged_sections() {
    let suite = Suite::new("versions-rename-move-changelog");
    let repo = TestRepo::init(suite.scenario("rename"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: tool
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file(
        "docs/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## tool 1.0.0

            - Initial release.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG while editing wording inside an existing
/// section passes through the merge-base config's previous `changelog_path`.
#[test]
fn moving_a_changelog_while_editing_historical_text_passes_via_config_history() {
    let suite = Suite::new("versions-move-changelog-edit");
    let repo = TestRepo::init(suite.scenario("move"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First release typo.
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file(
        "docs/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First release fixed wording.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}
