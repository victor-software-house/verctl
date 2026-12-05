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

/// A fragment for demo with `bump` and `summary`.
fn fragment_with(repo: &TestRepo<'_>, name: &str, bump: &str, summary: &str) {
    let _ = common::write_fragment(repo.root(), name, "demo", bump, summary);
}

/// A patch fragment for demo with `summary` as its entry.
fn fragment(repo: &TestRepo<'_>, name: &str, summary: &str) {
    fragment_with(repo, name, "patch", summary);
}

/// `verctl version --no-pr <extra...>` in `root`.
fn version_args(root: &Path, extra: &[&str]) -> Output {
    common::verctl()
        .current_dir(root)
        .args(["version", "--no-pr"])
        .args(extra)
        .output()
        .expect("run")
}

/// Runs `verctl version` with `extra`, requires it to pass, and commits what
/// it wrote as the Version PR's merge would.
fn release_args(repo: &TestRepo<'_>, extra: &[&str], subject: &str) {
    let output = version_args(repo.path(), extra);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    repo.commit(subject);
}

/// Runs `verctl version`, requires it to pass, and commits what it wrote as
/// the Version PR's merge would.
fn release(repo: &TestRepo<'_>, subject: &str) {
    release_args(repo, &[], subject);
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

/// Entering with `patch-rc`, continuing automatically on `patch`, and
/// graduating via `--graduate` requires zero `.config/ver.toml` edits and
/// lists both candidate fragments in the stable section.
#[test]
fn two_candidates_then_stable_lists_both_in_the_stable_section() {
    let suite = Suite::new("candidates-stable");
    let repo = released_repo(&suite, "two", "");
    fragment_with(&repo, "new-config.md", "patch-rc", "Read the new config.");
    repo.commit("feat: read the new config (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    assert_eq!(read(&repo, "Cargo.toml"), manifest("0.8.2-rc.1"));
    fragment(&repo, "fix-tag.md", "Fix the tag.");
    repo.commit("fix: the tag (#3)");
    release(&repo, "chore: release demo 0.8.2-rc.2 (#4)");
    assert_eq!(read(&repo, "Cargo.toml"), manifest("0.8.2-rc.2"));
    release_args(&repo, &["--graduate"], "chore: release demo 0.8.2 (#6)");
    assert_eq!(read(&repo, "Cargo.toml"), manifest("0.8.2"));
    assert_eq!(
        read(&repo, "CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 0.8.2 - 2026-12-05

            - Read the new config.
            - Fix the tag.

            ## demo 0.8.2-rc.2 - 2026-12-05

            - Fix the tag.

            ## demo 0.8.2-rc.1 - 2026-12-05

            - Read the new config.
        "}
    );
}

/// The first candidate under a new tag, with nothing pending, lists what the
/// earlier candidates carried instead of an empty section.
#[test]
fn a_new_tag_with_no_fragment_lists_the_earlier_candidates() {
    let suite = Suite::new("candidates-new-tag");
    let repo = released_repo(&suite, "new-tag", "");
    fragment_with(&repo, "one.md", "patch-beta", "Add one.");
    repo.commit("feat: one (#1)");
    release(&repo, "chore: release demo 0.8.2-beta.1 (#2)");
    fragment(&repo, "two.md", "Add two.");
    repo.commit("feat: two (#3)");
    release(&repo, "chore: release demo 0.8.2-beta.2 (#4)");
    release_args(
        &repo,
        &["--prerelease", "rc"],
        "chore: release demo 0.8.2-rc.1 (#6)",
    );
    assert!(read(&repo, "Cargo.toml").contains(r#"version = "0.8.2-rc.1""#));
    assert!(
        read(&repo, "CHANGELOG.md").starts_with(indoc! {"
            # Changelog

            ## demo 0.8.2-rc.1 - 2026-12-05

            - Add one.
            - Add two.

            ## demo 0.8.2-beta.2 - 2026-12-05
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
    let repo = released_repo(&suite, "reused", "");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    fragment_with(&repo, "fix.md", "patch-rc", "Fix the old bug.");
    repo.commit("fix: the old bug (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    fragment_with(&repo, "fix.md", "graduate", "Fix the new bug.");
    repo.commit("fix: the new bug (#3)");
    release(&repo, "chore: release demo 0.8.2 (#4)");
    assert!(
        read(&repo, "CHANGELOG.md").starts_with(indoc! {"
            # Changelog

            ## demo [0.8.2](https://github.com/acme/demo/compare/v0.8.2-rc.1...v0.8.2) - 2026-12-05

            - Fix the old bug ([#1](https://github.com/acme/demo/pull/1)).
            - Fix the new bug ([#3](https://github.com/acme/demo/pull/3)).
        "}),
        "{}",
        read(&repo, "CHANGELOG.md")
    );
}

/// A shallow clone that ends before a candidate's Version PR would build a
/// short stable section, so `version --graduate` fails, naming the commit, and
/// writes nothing.
#[test]
fn a_shallow_clone_fails_before_any_file_changes() {
    let suite = Suite::new("candidates-shallow");
    let repo = released_repo(&suite, "shallow", "");
    fragment_with(&repo, "one.md", "patch-rc", "Add one.");
    repo.commit("feat: one (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    repo.file("README.md", "Notes.\n");
    let tip = repo.commit("chore: unrelated");
    repo.file(".git/shallow", format!("{tip}\n"));
    let cargo = read(&repo, "Cargo.toml");
    let changelog = read(&repo, "CHANGELOG.md");
    let output = version_args(repo.path(), &["--graduate"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains(&tip), "{stderr}");
    assert_eq!(read(&repo, "Cargo.toml"), cargo);
    assert_eq!(read(&repo, "CHANGELOG.md"), changelog);
}

/// An empty-body `graduate` fragment graduates cleanly using the recovered
/// candidate fragments without emitting a blank bullet.
#[test]
fn empty_body_graduate_fragment_rolls_up_candidates_cleanly() {
    let suite = Suite::new("candidates-empty-graduate");
    let repo = released_repo(&suite, "empty-grad", "");
    fragment_with(&repo, "one.md", "patch-rc", "Add feature one.");
    repo.commit("feat: one (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    fragment_with(&repo, "grad.md", "graduate", "");
    repo.commit("chore: graduate (#3)");
    release(&repo, "chore: release demo 0.8.2 (#4)");
    assert!(read(&repo, "Cargo.toml").contains(r#"version = "0.8.2""#));
    assert!(
        read(&repo, "CHANGELOG.md").starts_with(indoc! {"
            # Changelog

            ## demo 0.8.2 - 2026-12-05

            - Add feature one.

            ## demo 0.8.2-rc.1 - 2026-12-05
        "}),
        "{}",
        read(&repo, "CHANGELOG.md")
    );
}

/// Graduation rollup omits `prerelease_only` fragments, omits superseded
/// entries while merging their PR links onto the superseding bullet, and
/// substitutes `stable_summary` with scope and migration instructions.
#[test]
fn graduation_rollup_resolves_supersedes_prerelease_only_and_stable_summary() {
    let suite = Suite::new("candidates-structured-rollup");
    let repo = released_repo(&suite, "rollup", "");
    repo.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.8.1 - 2026-12-01

            - Initial release.
        "},
    );
    repo.commit("docs: seed prior stable changelog");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.file(
        ".changeset/add-foo.md",
        indoc! {"
            ---
            demo: minor-rc
            _:
              kind: feat
              scope: core
            ---

            Add Foo API.
        "},
    );
    repo.commit("feat: add Foo (#1)");
    release(&repo, "chore: release demo 0.9.0-rc.1 (#2)");

    repo.file(
        ".changeset/debug-rc.md",
        indoc! {"
            ---
            demo: patch
            _:
              kind: fix
              prerelease_only: true
            ---

            Fix RC-only debug print.
        "},
    );
    repo.file(
        ".changeset/rename-foo.md",
        indoc! {r#"
            ---
            demo: patch
            _:
              kind: breaking
              scope: core
              highlight: true
              supersedes:
                - add-foo
              stable_summary: "Add Bar API"
              migration: |
                Replace `Foo` with `Bar`.
            ---

            Rename Foo to Bar.
        "#},
    );
    repo.commit("feat: rename Foo to Bar (#3)");
    release(&repo, "chore: release demo 0.9.0-rc.2 (#4)");
    release_args(&repo, &["--graduate"], "chore: release demo 0.9.0 (#5)");

    assert!(
        read(&repo, "CHANGELOG.md").starts_with(indoc! {"
            # Changelog

            ## demo [0.9.0](https://github.com/acme/demo/compare/v0.8.1...v0.9.0) - 2026-12-05

            ### Breaking

            - **core**: Add Bar API ([#3](https://github.com/acme/demo/pull/3), [#1](https://github.com/acme/demo/pull/1)).

              **Migration:**
              Replace `Foo` with `Bar`.

            ## demo [0.9.0-rc.2](https://github.com/acme/demo/compare/v0.9.0-rc.1...v0.9.0-rc.2) - 2026-12-05
        "}),
        "{}",
        read(&repo, "CHANGELOG.md")
    );
}

/// Offline `check versions` replay keeps a Version PR valid across midnight
/// UTC (preserving the valid ISO date from HEAD) and consumes
/// `.changeset/RELEASE_HEADER.md`.
#[test]
fn version_check_preserves_date_across_midnight_and_consumes_release_header() {
    let suite = Suite::new("candidates-date-across-midnight");
    let repo = released_repo(&suite, "midnight", "");
    repo.file(
        ".changeset/RELEASE_HEADER.md",
        indoc! {"
            ---
            headline: Structured notes
            ---

            Declarative templates across every Markdown surface.
        "},
    );
    fragment(&repo, "feat.md", "Add templates.");
    let tip = repo.commit("feat: add templates (#1)");
    repo.git(&["update-ref", "refs/remotes/origin/main", &tip]);
    repo.git(&["checkout", "-q", "-b", "verctl/release/main"]);
    release(&repo, "chore: release demo 0.8.2");
    assert!(!repo.path().join(".changeset/RELEASE_HEADER.md").exists());
    assert!(
        read(&repo, "CHANGELOG.md").starts_with(indoc! {"
            # Changelog

            ## demo 0.8.2 - 2026-12-05

            Declarative templates across every Markdown surface.

            - Add templates.
        "}),
        "{}",
        read(&repo, "CHANGELOG.md")
    );

    let next_day = common::verctl()
        .current_dir(repo.path())
        .env("SOURCE_DATE_EPOCH", "1796515200")
        .args(["check", "versions"])
        .output()
        .expect("check next day");
    assert!(
        next_day.status.success(),
        "{}",
        String::from_utf8_lossy(&next_day.stderr)
    );
}

/// `check versions` replays a config-free `--graduate` Version PR
/// deterministically and rejects a forged numeric version jump.
#[test]
fn version_check_replays_config_free_graduation_and_rejects_forged_jump() {
    let suite = Suite::new("candidates-replay-graduate");
    let repo = released_repo(&suite, "replay", "");
    fragment_with(&repo, "one.md", "patch-rc", "Add feature one.");
    repo.commit("feat: one (#1)");
    release(&repo, "chore: release demo 0.8.2-rc.1 (#2)");
    let tip = common::git(repo.path(), &["rev-parse", "HEAD"]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &tip]);
    repo.git(&["checkout", "-q", "-b", "verctl/release/main"]);
    release_args(&repo, &["--graduate"], "chore: release demo 0.8.2");

    let valid = common::verctl()
        .current_dir(repo.path())
        .args(["check", "versions"])
        .output()
        .expect("check valid");
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );

    repo.file("Cargo.toml", manifest("0.9.0"));
    repo.commit("forged jump");
    let forged = common::verctl()
        .current_dir(repo.path())
        .args(["check", "versions"])
        .output()
        .expect("check forged");
    assert!(!forged.status.success());
    let stderr = String::from_utf8_lossy(&forged.stderr);
    assert!(stderr.contains("package.version"), "{stderr}");
}

/// `release.yml` sets `VERCTL_PRERELEASE` beside `VERCTL_GRADUATE=false`:
/// `ver version` accepts that combination, enters `rc`, and rejects setting
/// both to active values at once.
#[test]
fn version_accepts_prerelease_env_beside_false_graduate_and_rejects_both_active() {
    let suite = Suite::new("candidates-env-prerelease");
    let repo = released_repo(&suite, "env-pre", "");
    fragment(&repo, "feat.md", "Add env support.");
    repo.commit("feat: add env support (#1)");

    let conflict = common::verctl()
        .current_dir(repo.path())
        .env("VERCTL_PRERELEASE", "rc")
        .env("VERCTL_GRADUATE", "true")
        .args(["version", "--no-pr"])
        .output()
        .expect("conflict");
    assert!(!conflict.status.success());
    let stderr = String::from_utf8_lossy(&conflict.stderr);
    assert!(
        stderr.contains("--prerelease and --graduate cannot be used together"),
        "{stderr}"
    );

    let output = common::verctl()
        .current_dir(repo.path())
        .env("VERCTL_PRERELEASE", "rc")
        .env("VERCTL_GRADUATE", "false")
        .env("VERCTL_PACKAGE", "demo")
        .args(["version", "--no-pr"])
        .output()
        .expect("run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(read(&repo, "Cargo.toml"), manifest("0.8.2-rc.1"));
}
