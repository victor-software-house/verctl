//! What `version` is allowed to write: `prepare.after`, lockfile owners,
//! `pins`, consumed fragments, and unexpected dirty paths.

mod lockfiles;

use std::path::Path;
use std::process::Output;

use indoc::{formatdoc, indoc};
use verctl::config::Config;
use verctl::publish;

use crate::common;
use crate::common::{SnapshotScope, Suite, TestRepo};

fn write_min(repo: &TestRepo<'_>, extra: &str) {
    let _ = common::write_config(
        repo.root(),
        &formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
            {extra}
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    )
    .file(
        ".changeset/one.md",
        indoc! {"
            ---
            demo: patch
            ---

            Bump.
        "},
    );
}

fn prepare(root: &Path) -> Output {
    common::verctl()
        .current_dir(root)
        .args(["bump", "--no-pr"])
        .output()
        .unwrap()
}

#[test]
fn after_may_write_declared_globs() {
    let suite = Suite::new("prepare-stage-globs");
    let repo = TestRepo::init(suite.scenario("globs"));
    write_min(
        &repo,
        indoc! {"
            prepare:
              after: [touch, src/version.rs]
              stage: [src/version.rs]
        "},
    );
    repo.root().dir("src");
    repo.commit("init");
    let output = prepare(repo.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(repo.root().exists("src/version.rs"));
}

#[test]
fn after_deleted_staged_file_is_collected() {
    let suite = Suite::new("prepare-stage-deleted");
    let repo = TestRepo::init(suite.scenario("deleted"));
    write_min(
        &repo,
        indoc! {"
            prepare:
              after: [rm, src/gone.rs]
              stage: [src/gone.rs]
        "},
    );
    repo.file("src/gone.rs", "old\n");
    repo.commit("init");
    let output = prepare(repo.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!repo.root().exists("src/gone.rs"));
}

#[test]
fn after_unexpected_path_fails() {
    let suite = Suite::new("prepare-stage-unexpected");
    let repo = TestRepo::init(suite.scenario("unexpected"));
    write_min(
        &repo,
        indoc! {"
            prepare:
              after: [touch, secret.env]
        "},
    );
    repo.commit("init");
    let output = prepare(repo.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: version produced unexpected paths (declare them in prepare.stage):
    secret.env
    ");
}

#[test]
fn bunfig_is_passed_as_config() {
    let suite = Suite::new("prepare-stage-bunfig");
    let root = suite.scenario("bunfig");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: "@org/pkg"
                path: package.json
                registry: github
        "#},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "@org/pkg", "version": "0.0.1" }
        "#},
    );
    root.file(
        "bunfig.toml",
        indoc! {r#"
            [install.scopes]
            "@org" = { url = "https://npm.pkg.github.com", token = "$GITHUB_TOKEN" }
        "#},
    );
    let planned = publish::plan(
        &Config::load(&root.path().join(common::TEST_CONFIG_FILE)).unwrap(),
        root.path(),
    )
    .unwrap();
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(
        planned.packages[0].argv.join(" "),
        @"bun publish --tolerate-republish --cwd <root> --config <root>/bunfig.toml"
    );
}

/// The tag names the Version PR commit, so a pin rewritten after publish
/// never reaches the tree a consumer fetches by ref. `version` writes it.
#[test]
fn pins_move_with_the_bump() {
    let suite = Suite::new("prepare-stage-pins-move");
    let repo = TestRepo::init(suite.scenario("pins"));
    write_min(
        &repo,
        indoc! {r#"
            pins:
              - file: consumer/mise.toml
                tool: "github:acme/demo"
                package: demo
        "#},
    );
    repo.file(
        "consumer/mise.toml",
        indoc! {r#"
            [tools]
            "github:acme/demo" = "1.0.0"

            [task_config]
            includes = [
              "git::https://github.com/acme/demo.git//tasks/demo?ref=v1.0.0",
            ]
        "#},
    );
    repo.commit("init");
    let output = prepare(repo.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(
        repo.root().read("consumer/mise.toml"),
        indoc! {r#"
            [tools]
            "github:acme/demo" = "1.0.1"

            [task_config]
            includes = [
              "git::https://github.com/acme/demo.git//tasks/demo?ref=v1.0.1",
            ]
        "#},
        "the tool pin and the ?ref= both name the version being released"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("consumer/mise.toml"), "{stdout}");
}

/// A rewritten pin is part of the release and no surprise in the worktree.
/// Without that, the dirty check would reject the file `version` wrote.
#[test]
fn a_rewritten_pin_is_not_unexpected_dirt() {
    let suite = Suite::new("prepare-stage-pin-not-dirt");
    let repo = TestRepo::init(suite.scenario("pin"));
    write_min(
        &repo,
        indoc! {r#"
            pins:
              - file: pinned.toml
                tool: "github:acme/demo"
                package: demo
        "#},
    );
    repo.file(
        "pinned.toml",
        indoc! {r#"
            [tools]
            "github:acme/demo" = "1.0.0"
        "#},
    );
    repo.commit("init");
    let output = prepare(repo.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(!stderr.contains("prepare.stage"), "{stderr}");
}

#[test]
fn a_pin_naming_no_configured_package_is_refused() {
    let suite = Suite::new("prepare-stage-pin-undeclared");
    let repo = TestRepo::init(suite.scenario("pin"));
    write_min(
        &repo,
        indoc! {r#"
            pins:
              - file: pinned.toml
                tool: "github:acme/ghost"
                package: ghost
        "#},
    );
    let body = indoc! {r#"
        [tools]
        "github:acme/ghost" = "1.0.0"
    "#};
    repo.file("pinned.toml", body);
    repo.commit("init");
    let output = prepare(repo.path());
    assert!(
        !output.status.success(),
        "an undeclared pin package must fail config validation"
    );
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @r#"
    ver: .config/ver.yaml:7:14: pins[0].package: "ghost" is not a declared package;
    name one listed under packages
    "#);
    assert_eq!(
        repo.root().read("pinned.toml"),
        body,
        "a rejected config must leave the pinned file untouched"
    );
}

#[test]
fn a_dry_run_reports_the_pin_without_writing_it() {
    let suite = Suite::new("prepare-stage-pin-dry-run");
    let repo = TestRepo::init(suite.scenario("pin"));
    write_min(
        &repo,
        indoc! {r#"
            pins:
              - file: pinned.toml
                tool: "github:acme/demo"
                package: demo
        "#},
    );
    let body = indoc! {r#"
        [tools]
        "github:acme/demo" = "1.0.0"
    "#};
    repo.file("pinned.toml", body);
    repo.commit("init");
    let output = common::verctl()
        .current_dir(repo.path())
        .args(["bump", "--no-pr", "--dry-run"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("pinned.toml"), "{stdout}");
    assert_eq!(
        repo.root().read("pinned.toml"),
        body,
        "a dry run names the file it would rewrite and rewrites nothing"
    );
}

/// Pins move with the bump, not with whatever a manifest happens to say.
/// A pin left one release behind on purpose is not this release's business.
#[test]
fn a_pin_on_a_package_no_fragment_bumped_stays_where_it_is() {
    let suite = Suite::new("prepare-stage-pin-unbumped");
    let repo = TestRepo::init(suite.scenario("pin"));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
              - name: other
                path: other/Cargo.toml

            pins:
              - file: pinned.toml
                tool: "github:acme/other"
                package: other
        "#},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    )
    .file(
        "other/Cargo.toml",
        indoc! {r#"
            [package]
            name = "other"
            version = "3.0.0"
        "#},
    );
    let lagging = indoc! {r#"
        [tools]
        "github:acme/other" = "2.0.0"
    "#};
    repo.file("pinned.toml", lagging).file(
        ".changeset/one.md",
        indoc! {"
            ---
            demo: patch
            ---

            Bump.
        "},
    );
    repo.commit("init");
    let output = prepare(repo.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        repo.root().read("pinned.toml"),
        lagging,
        "no fragment named `other`, so its pin is not this release's business"
    );
}

/// A pin that cannot be rewritten is caught before anything is written.
/// Otherwise prepare stops with versions bumped, no changelog, and the
/// fragments still on disk.
#[test]
fn a_broken_pin_fails_before_any_manifest_moves() {
    let suite = Suite::new("prepare-stage-broken-pin");
    let repo = TestRepo::init(suite.scenario("pin"));
    write_min(
        &repo,
        indoc! {r#"
            pins:
              - file: pinned.toml
                tool: "github:acme/demo"
                package: demo
        "#},
    );
    repo.file("pinned.toml", "# no [tools] table\n");
    repo.commit("init");
    let output = prepare(repo.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"ver: ./pinned.toml has no [tools]");
    assert_eq!(
        repo.root().read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
        "the manifest must not move when a pin cannot be rewritten"
    );
    assert!(
        repo.root().exists(".changeset/one.md"),
        "the fragment must survive a failed prepare"
    );
}

/// What a pre-commit hook exports for its own git: `GIT_INDEX_FILE` names a
/// temporary index relative to the repository root, beside `GIT_DIR` and
/// `GIT_WORK_TREE`.
const HOOK_ENV: [(&str, &str); 3] = [
    ("GIT_INDEX_FILE", ".git/hook-index"),
    ("GIT_DIR", ".git"),
    ("GIT_WORK_TREE", "."),
];

fn verctl(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    common::verctl()
        .current_dir(root)
        .args(args)
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

/// verctl reads the repository on disk and ignores the variables a hook
/// exports. The hook's index here is empty, so honouring it would leave the
/// committed template untracked and fail the run. The index keeps its bytes,
/// whether verctl reads it through the template plan or through status, and
/// the dry run leaves `git status` clean.
#[test]
fn prepare_ignores_hook_variables() {
    let suite = Suite::new("prepare-stage-hook-vars");
    let repo = TestRepo::init(suite.scenario("hooks"));
    write_min(&repo, "");
    repo.file(
        ".config/templates/served.txt.jinja",
        indoc! {r#"
            demo {{ versions["demo"] }}
        "#},
    );
    repo.commit("init");
    repo.git(&["read-tree", "--empty", "--index-output=.git/hook-index"]);
    let index = repo.root().read_bytes(".git/index");
    let dry_run = ["bump", "--no-pr", "--dry-run", "--color", "never"];
    let plain = verctl(repo.path(), &dry_run, &[]);
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let hooked = verctl(repo.path(), &dry_run, &HOOK_ENV);
    assert!(
        hooked.status.success(),
        "{}",
        String::from_utf8_lossy(&hooked.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&hooked.stdout),
        String::from_utf8_lossy(&plain.stdout)
    );
    assert_eq!(repo.root().read_bytes(".git/index"), index);
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
    let index = repo.root().read_bytes(".git/index");
    let applied = verctl(repo.path(), &["bump", "--no-pr"], &HOOK_ENV);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert_eq!(repo.root().read_bytes(".git/index"), index);
    assert!(repo.root().exists("served.txt"));
}
