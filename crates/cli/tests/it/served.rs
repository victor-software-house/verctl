//! `check` against served files and pins, and `render` as the command that
//! fixes what `check` refuses. Both run through the binary in a real
//! repository.

use std::process::Output;

use indoc::indoc;

use crate::common::{self, Suite, TestRepo, stderr};

const TEMPLATE: &str = ".config/templates/notes.md.jinja";
const SERVED: &str = "notes.md";

/// A repository at `demo` 0.1.0 that serves `notes.md` from a template and
/// pins `tools.toml`, with every file committed and matching.
fn repo<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml

            patterns:
              tool:
                match: "demo@{version}"
                occurrences: once
                whole_line: true

            pins:
              - file: tools.toml
                package: demo
                patterns: [tool]
        "#},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#},
    )
    .file(
        TEMPLATE,
        indoc! {r#"
            Install demo {{ versions["demo"] }}.
        "#},
    )
    .file(SERVED, "Install demo 0.1.0.\n")
    .file("tools.toml", "demo@0.1.0\n");
    repo.root().dir(".changeset");
    repo.commit("init");
    repo
}

fn verctl(repo: &TestRepo<'_>, args: &[&str]) -> Output {
    common::verctl()
        .current_dir(repo.path())
        .args(args)
        .args(["--color", "never"])
        .output()
        .expect("spawn")
}

#[test]
fn check_passes_when_every_served_file_matches() {
    let suite = Suite::new("served-check-pass");
    let repo = repo(&suite, "pass");
    let output = verctl(&repo, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

/// A hand edit fails `check` with no fragment pending, and `render` puts the
/// rendered bytes back.
#[test]
fn render_reverts_a_hand_edited_served_file() {
    let suite = Suite::new("served-render-reverts");
    let repo = repo(&suite, "reverts");
    repo.file(SERVED, "Install demo 9.9.9.\n");
    let output = verctl(&repo, &["check"]);
    assert!(!output.status.success());
    insta::assert_snapshot!(stderr(&output), @"
    ver: 1 served file(s) differ from the versions on HEAD; run `verctl render` to
    write them:
    notes.md: differs from what .config/templates/notes.md.jinja renders
    ");

    let output = verctl(&repo, &["render"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(repo.root().read(SERVED), "Install demo 0.1.0.\n");
    let output = verctl(&repo, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

/// A template edited with no fragment pending fails `check` until `render`
/// writes its output.
#[test]
fn a_template_edit_fails_check_until_render() {
    let suite = Suite::new("served-template-edit");
    let repo = repo(&suite, "edit");
    repo.file(
        TEMPLATE,
        indoc! {r#"
            Install demo {{ versions["demo"] }} with mise.
        "#},
    );
    let output = verctl(&repo, &["check"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains(SERVED), "{}", stderr(&output));

    let output = verctl(&repo, &["render", "--dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(repo.root().read(SERVED), "Install demo 0.1.0.\n");

    let output = verctl(&repo, &["render"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(repo.root().read(SERVED), "Install demo 0.1.0 with mise.\n");
    let output = verctl(&repo, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

/// A pin left at another version, and one whose pattern does not match, both
/// fail `check` and are named.
#[test]
fn check_names_a_stale_pin() {
    let suite = Suite::new("served-stale-pin");
    let repo = repo(&suite, "stale");
    repo.file("tools.toml", "demo@0.0.9\n");
    let output = verctl(&repo, &["check"]);
    assert!(!output.status.success());
    insta::assert_snapshot!(stderr(&output), @"
    ver: 1 served file(s) differ from the versions on HEAD; run `verctl render` to
    write them:
    tools.toml: names a version other than demo 0.1.0
    ");

    repo.file("tools.toml", "nothing pinned here\n");
    insta::assert_snapshot!(stderr(&verctl(&repo, &["check"])), @r#"
    ver: 1 served file(s) differ from the versions on HEAD; run `verctl render` to
    write them:
    tools.toml: pin ./tools.toml: pattern "demo@{version}" matches 0 times, expected
    exactly once
    "#);
}

/// A file a template renders and a `pins` entry rewrites has two owners:
/// `version` refuses before it writes anything, and `check` and `render`
/// refuse too.
#[test]
fn a_file_with_two_owners_is_refused_before_any_write() {
    let suite = Suite::new("served-two-owners");
    let repo = repo(&suite, "owners");
    repo.file(
        ".config/templates/tools.toml.jinja",
        "demo@{{ versions[\"demo\"] }}\n",
    );
    repo.git(&["add", "-A"]);
    repo.file(
        ".changeset/fix.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix.
        "},
    );
    let [version_err, check_err, render_err] =
        [&["version"][..], &["check"], &["render"]].map(|verb| {
            let output = verctl(&repo, verb);
            assert!(!output.status.success(), "{verb:?}");
            stderr(&output)
        });
    assert_eq!(check_err, version_err, "check stderr matches version");
    assert_eq!(render_err, version_err, "render stderr matches version");
    insta::assert_snapshot!(version_err, @"
    ver: tools.toml has two owners: template .config/templates/tools.toml.jinja
    renders it, and the pins entry for tools.toml (package demo) rewrites it; keep
    one
    ");
    assert_eq!(
        repo.root().read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#}
    );
    assert_eq!(repo.root().read("tools.toml"), "demo@0.1.0\n");
}

/// A candidate where a pin's version goes is a version verctl wrote, so
/// `version` moves it with the manifest and the pinned file contains the new
/// version.
#[test]
fn a_prerelease_pin_moves_with_the_version() {
    let suite = Suite::new("served-prerelease-pin");
    let repo = repo(&suite, "prerelease");
    repo.file("tools.toml", "demo@0.1.0-rc.1\n");
    repo.git(&["commit", "-qam", "prerelease"]);
    repo.file(
        ".changeset/fix.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix.
        "},
    );
    let output = verctl(&repo, &["version"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(repo.root().read("tools.toml"), "demo@0.1.1\n");
    assert!(
        repo.root()
            .read("Cargo.toml")
            .contains(r#"version = "0.1.1""#)
    );
}
