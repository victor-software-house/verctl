//! Release candidates through `verctl version`, in a git history built the
//! way Version PRs build it: each candidate's Version PR consumes its
//! fragments, and the stable version after them lists every one.

use std::path::Path;
use std::process::Output;

use indoc::{formatdoc, indoc};

use crate::common::{self, Suite, TestRepo};

/// The demo package, with `setting` as an extra line under it, such as
/// `prerelease: rc`, or none.
fn configure(repo: &TestRepo<'_>, setting: &str) {
    let _ = common::write_config(
        repo.root(),
        &formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                {setting}
        "},
    );
}

fn manifest(version: &str) -> String {
    formatdoc! {r#"
        [package]
        name = "demo"
        version = "{version}"
    "#}
}

/// A patch fragment for demo with `summary` as its entry.
fn fragment(repo: &TestRepo<'_>, name: &str, summary: &str) {
    let _ = common::write_fragment(repo.root(), name, "demo", "patch", summary);
}

/// `verctl version --no-pr` in `root`.
fn version(root: &Path) -> Output {
    common::verctl()
        .current_dir(root)
        .args(["version", "--no-pr"])
        .output()
        .expect("run")
}

/// Runs `verctl version`, requires it to pass, and commits what it wrote as
/// the Version PR's merge would.
fn release(repo: &TestRepo<'_>, subject: &str) {
    let output = version(repo.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    repo.commit(subject);
}

fn read(repo: &TestRepo<'_>, name: &str) -> String {
    repo.root().read(name)
}

/// A repository at demo 0.8.1, released, with an empty `.changeset/`.
fn released_repo<'suite>(suite: &'suite Suite, name: &str, setting: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    configure(&repo, setting);
    repo.file("Cargo.toml", manifest("0.8.1"));
    repo.file(".changeset/README.md", "Fragments.\n");
    repo.commit("chore: release demo 0.8.1");
    repo
}

/// Two candidates each consume one fragment, then the key goes, and the
/// stable section lists both while the candidate sections stay below it.
#[test]
fn two_candidates_then_stable_lists_both_in_the_stable_section() {
    let suite = Suite::new("candidates-stable");
    let repo = released_repo(&suite, "two", "prerelease: rc");
    fragment(&repo, "new-config.md", "Read the new config.");
    repo.commit("feat: read the new config (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    fragment(&repo, "fix-tag.md", "Fix the tag.");
    repo.commit("fix: the tag (#3)");
    release(&repo, "chore: release demo 0.8.2-rc.2 (#4)");
    configure(&repo, "");
    repo.commit("chore: release demo stable (#5)");
    release(&repo, "chore: release demo 0.8.2 (#6)");
    assert!(read(&repo, "Cargo.toml").contains(r#"version = "0.8.2""#));
    assert_eq!(
        read(&repo, "CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 0.8.2

            - Read the new config.
            - Fix the tag.

            ## demo 0.8.2-rc.2

            - Fix the tag.

            ## demo 0.8.2-rc.1

            - Read the new config.
        "}
    );
}

/// The first candidate under a new tag, with nothing pending, lists what the
/// earlier candidates carried instead of an empty section.
#[test]
fn a_new_tag_with_no_fragment_lists_the_earlier_candidates() {
    let suite = Suite::new("candidates-new-tag");
    let repo = released_repo(&suite, "new-tag", "prerelease: beta");
    fragment(&repo, "one.md", "Add one.");
    repo.commit("feat: one (#1)");
    release(&repo, "chore: release demo 0.8.2-beta.1 (#2)");
    fragment(&repo, "two.md", "Add two.");
    repo.commit("feat: two (#3)");
    release(&repo, "chore: release demo 0.8.2-beta.2 (#4)");
    configure(&repo, "prerelease: rc");
    repo.commit("chore: move demo to rc (#5)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#6)");
    assert!(read(&repo, "Cargo.toml").contains(r#"version = "0.8.2-rc.1""#));
    assert!(
        read(&repo, "CHANGELOG.md").starts_with(indoc! {"
            # Changelog

            ## demo 0.8.2-rc.1

            - Add one.
            - Add two.

            ## demo 0.8.2-beta.2
        "}),
        "{}",
        read(&repo, "CHANGELOG.md")
    );
}

/// A pending fragment that reuses the file name of one a candidate consumed
/// keeps its own link, and so does the consumed one.
#[test]
fn a_reused_fragment_name_links_each_entry_to_its_own_pull_request() {
    let suite = Suite::new("candidates-reused-name");
    let repo = released_repo(&suite, "reused", "prerelease: rc");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    fragment(&repo, "fix.md", "Fix the old bug.");
    repo.commit("fix: the old bug (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    configure(&repo, "");
    fragment(&repo, "fix.md", "Fix the new bug.");
    repo.commit("fix: the new bug (#3)");
    release(&repo, "chore: release demo 0.8.2 (#4)");
    assert!(
        read(&repo, "CHANGELOG.md").starts_with(indoc! {"
            # Changelog

            ## demo 0.8.2

            - Fix the old bug ([#1](https://github.com/acme/demo/pull/1)).
            - Fix the new bug ([#3](https://github.com/acme/demo/pull/3)).
        "}),
        "{}",
        read(&repo, "CHANGELOG.md")
    );
}

/// A shallow clone that ends before a candidate's Version PR would build a
/// short stable section, so `version` fails, naming the commit, and writes
/// nothing.
#[test]
fn a_shallow_clone_fails_before_any_file_changes() {
    let suite = Suite::new("candidates-shallow");
    let repo = released_repo(&suite, "shallow", "prerelease: rc");
    fragment(&repo, "one.md", "Add one.");
    repo.commit("feat: one (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    configure(&repo, "");
    let boundary = repo.commit("chore: release demo stable (#3)");
    repo.file(".git/shallow", format!("{boundary}\n"));
    let cargo = read(&repo, "Cargo.toml");
    let changelog = read(&repo, "CHANGELOG.md");
    let output = version(repo.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains(&boundary), "{stderr}");
    assert_eq!(read(&repo, "Cargo.toml"), cargo);
    assert_eq!(read(&repo, "CHANGELOG.md"), changelog);
}
