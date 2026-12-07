use indoc::indoc;

use super::{ORIGIN, Repo, crate_repo, fragment};
use crate::common::Suite;

#[test]
fn a_version_pr_that_edits_the_new_changelog_section_fails() {
    let suite = Suite::new("content-edit-changelog");
    let repo = crate_repo(&suite, "edit", Some("demo: patch"));
    repo.version_step();
    let tampered = repo
        .read("CHANGELOG.md")
        .replace("- Change (", "- Edited (");
    repo.write("CHANGELOG.md", &tampered);
    repo.commit();
    repo.fails_naming(&["CHANGELOG.md", "line"]);
}

#[test]
fn a_version_pr_that_adds_a_bullet_to_the_new_changelog_section_fails() {
    let suite = Suite::new("content-extra-bullet");
    let repo = crate_repo(&suite, "bullet", Some("demo: patch"));
    repo.version_step();
    let tampered = repo.read("CHANGELOG.md").replace(
        "- Change (",
        indoc! {"
            - Sneaky extra.
            - Change ("},
    );
    repo.write("CHANGELOG.md", &tampered);
    repo.commit();
    repo.fails_naming(&["CHANGELOG.md", "line"]);
}

/// Offline replay accepts an external contributor credit appended to a PR link
/// when `version --pr` ran with a GitHub token, while rejecting credits for
/// internal authors or non-GitHub profile URLs.
#[test]
fn a_version_pr_external_author_credit_passes_while_internal_or_bogus_credits_fail() {
    let suite = Suite::new("content-external-author");
    let repo = Repo::new(
        &suite,
        "author",
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
            changelog:
              internal_authors:
                - maintainer
        "},
    );
    repo.write(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    repo.write("src/lib.rs", "");
    repo.write(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## 1.0.0

            - Start.
        "},
    );
    repo.write(".changeset/fix.md", &fragment("demo: patch"));
    let sha = repo.0.commit("Fix bug (#42)");
    repo.0.git(&["remote", "add", "origin", ORIGIN]);
    repo.0
        .git(&["update-ref", "refs/remotes/origin/main", &sha]);
    repo.0.git(&["checkout", "-q", "-b", "verctl/release/main"]);
    repo.version_step();
    let base_changelog = repo.read("CHANGELOG.md");
    assert!(
        base_changelog.contains("([#42](https://github.com/victor-software-house/demo/pull/42))."),
        "{base_changelog}"
    );

    let credited = base_changelog.replace(
        "([#42](https://github.com/victor-software-house/demo/pull/42)).",
        "([#42](https://github.com/victor-software-house/demo/pull/42) by [@alice](https://github.com/alice)).",
    );
    repo.write("CHANGELOG.md", &credited);
    repo.passes();

    let internal = base_changelog.replace(
        "([#42](https://github.com/victor-software-house/demo/pull/42)).",
        "([#42](https://github.com/victor-software-house/demo/pull/42) by [@maintainer](https://github.com/maintainer)).",
    );
    repo.write("CHANGELOG.md", &internal);
    repo.fails_naming(&["CHANGELOG.md", "line"]);

    let bogus = base_changelog.replace(
        "([#42](https://github.com/victor-software-house/demo/pull/42)).",
        "([#42](https://github.com/victor-software-house/demo/pull/42) by [@alice](https://evil.example/alice)).",
    );
    repo.write("CHANGELOG.md", &bogus);
    repo.fails_naming(&["CHANGELOG.md", "line"]);
}
