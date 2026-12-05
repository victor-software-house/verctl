//! What `version` is allowed to write: `prepare.after`, lockfile owners,
//! `pins`, consumed fragments, and unexpected dirty paths.
#![allow(
    clippy::unwrap_used,
    reason = "fixture setup unwraps; a broken fixture fails the test"
)]

use std::path::Path;
use std::process::Output;

use indoc::{formatdoc, indoc};
use verctl::config::Config;
use verctl::publish;

use crate::common::{self, Suite, TestRepo};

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
        .args(["version", "--no-pr"])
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
    let argv: Vec<String> = planned.packages[0]
        .argv
        .iter()
        .map(|part| part.replace(&root.path().display().to_string(), "<root>"))
        .collect();
    insta::assert_snapshot!(argv.join(" "), @"bun publish --tolerate-republish --cwd <root> --config <root>/bunfig.toml");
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
        .args(["version", "--no-pr", "--dry-run"])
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
    let dry_run = ["version", "--no-pr", "--dry-run", "--color", "never"];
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
    let applied = verctl(repo.path(), &["version", "--no-pr"], &HOOK_ENV);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert_eq!(repo.root().read_bytes(".git/index"), index);
    assert!(repo.root().exists("served.txt"));
}

/// A crate at 0.3.0 with a tracked `Cargo.lock`, a pending `demo: patch`, and
/// `extra` appended to the config.
fn locked_crate<'suite>(suite: &'suite Suite, name: &str, extra: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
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
            version = "0.3.0"
            edition = "2024"
        "#},
    )
    .file("src/lib.rs", "")
    .file(
        "Cargo.lock",
        indoc! {r#"
            # This file is automatically @generated by Cargo.
            # It is not intended for manual editing.
            version = 4

            [[package]]
            name = "demo"
            version = "0.3.0"
        "#},
    )
    .file(
        ".changeset/fix.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix.
        "},
    );
    repo.commit("init");
    repo
}

/// Runs `version --no-pr --format json` offline and returns its report.
fn version_json(root: &Path) -> serde_json::Value {
    let output = common::verctl()
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .args(["version", "--no-pr", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn the_version_step_refreshes_a_tracked_cargo_lock() {
    let suite = Suite::new("prepare-stage-cargo-lock");
    let repo = locked_crate(&suite, "lock", "");
    let report = version_json(repo.path());
    assert_eq!(
        report["after"],
        serde_json::json!(["cargo update --workspace"])
    );
    assert_eq!(
        repo.root().read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.3.1"
            edition = "2024"
        "#}
    );
    let lock = repo.root().read("Cargo.lock");
    assert!(lock.contains(r#"version = "0.3.1""#), "{lock}");
}

#[test]
fn prepare_after_that_repeats_the_lockfile_owner_runs_once() {
    let suite = Suite::new("prepare-stage-owner-once");
    let repo = locked_crate(
        &suite,
        "owner",
        indoc! {"
            prepare:
              after: [cargo, update, --workspace]
              stage: [Cargo.lock]
        "},
    );
    let report = version_json(repo.path());
    assert_eq!(
        report["after"],
        serde_json::json!(["cargo update --workspace"])
    );
    let lock = repo.root().read("Cargo.lock");
    assert!(lock.contains(r#"version = "0.3.1""#), "{lock}");
}

#[test]
fn a_fragment_that_bumps_nothing_is_consumed() {
    let suite = Suite::new("prepare-stage-none-bump");
    let repo = TestRepo::init(suite.scenario("none"));
    write_min(&repo, "");
    repo.root().remove(".changeset/one.md");
    repo.file(
        ".changeset/docs.md",
        indoc! {"
            ---
            demo: none
            ---

            Docs only.
        "},
    );
    repo.commit("init");
    let manifest = repo.root().read("Cargo.toml");
    let output = prepare(repo.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!repo.root().exists(".changeset/docs.md"));
    assert_eq!(repo.root().read("Cargo.toml"), manifest);
}

const BUN_PACKAGE: &str = indoc! {r#"
    {
      "name": "kairos",
      "version": "0.1.0",
      "private": true
    }
"#};

/// The root workspace of a `bun.lock` records no `version` key, and the package
/// has a private dependency that the owner's install would fetch.
const BUN_LOCK_ROOT_WITHOUT_VERSION: &str = indoc! {r#"
    {
      "lockfileVersion": 1,
      "workspaces": {
        "": {
          "name": "kairos",
          "devDependencies": {
            "@acme/private": "^1.0.0",
          },
        },
      },
      "packages": {
        "@acme/private": ["@acme/private@1.0.0", "", {}, "sha512-x"],
      },
    }
"#};

const BUN_LOCK_ROOT_WITH_VERSION: &str = indoc! {r#"
    {
      "lockfileVersion": 1,
      "workspaces": {
        "": {
          "name": "kairos",
          "version": "0.1.0",
        },
      },
      "packages": {},
    }
"#};

const UV_PYPROJECT: &str = indoc! {r#"
    [project]
    name = "My_Pkg"
    version = "0.2.0"
"#};

/// uv writes the project name normalised, `my-pkg` for `My_Pkg`.
const UV_LOCK: &str = indoc! {r#"
    version = 1
    requires-python = ">=3.12"

    [[package]]
    name = "my-pkg"
    version = "0.2.0"
    source = { virtual = "." }
"#};

const WORKSPACE_ROOT: &str = indoc! {r#"
    [workspace]
    members = ["member"]
    resolver = "3"

    [workspace.package]
    version = "1.0.0"
    edition = "2024"
"#};

const WORKSPACE_MEMBER: &str = indoc! {r#"
    [package]
    name = "member"
    version.workspace = true
    edition.workspace = true
"#};

const WORKSPACE_LOCK: &str = indoc! {r#"
    # This file is automatically @generated by Cargo.
    # It is not intended for manual editing.
    version = 4

    [[package]]
    name = "member"
    version = "1.0.0"
"#};

/// A committed repository that contains `files`, a config naming package `name`
/// at the first of them with no publisher, and a pending patch for it. uv has
/// no stock publisher, so a package without `publisher: none` fails the load.
fn repo_with<'suite>(
    suite: &'suite Suite,
    scenario: &str,
    name: &str,
    files: &[(&str, &str)],
) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(scenario));
    let _ = common::write_config(
        repo.root(),
        &formatdoc! {"
            packages:
              - name: {name}
                path: {path}
                publisher: none
        ", path = files[0].0},
    );
    for (path, body) in files {
        repo.file(path, body);
    }
    repo.file(
        ".changeset/fix.md",
        formatdoc! {"
            ---
            {name}: patch
            ---

            Fix.
        "},
    );
    repo.commit("init");
    repo
}

/// The commands `version --dry-run` lists, which are the ones a real run would
/// start.
fn planned_after(root: &Path) -> Vec<String> {
    let output = common::verctl()
        .current_dir(root)
        .args(["version", "--no-pr", "--dry-run", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    serde_json::from_value(report["after"].clone()).unwrap()
}

#[test]
fn a_bun_lock_whose_root_records_no_version_runs_no_owner() {
    let suite = Suite::new("prepare-stage-bun-no-version");
    let repo = repo_with(
        &suite,
        "bun",
        "kairos",
        &[
            ("package.json", BUN_PACKAGE),
            ("bun.lock", BUN_LOCK_ROOT_WITHOUT_VERSION),
        ],
    );
    let report = version_json(repo.path());
    assert_eq!(report["after"], serde_json::json!([]));
    assert_eq!(repo.root().read("bun.lock"), BUN_LOCK_ROOT_WITHOUT_VERSION);
    let status = repo.git(&["status", "--porcelain"]);
    assert!(!status.contains("bun.lock"), "{status}");
}

#[test]
fn a_bun_lock_whose_root_records_a_version_still_runs_bun_install() {
    let suite = Suite::new("prepare-stage-bun-version");
    let repo = repo_with(
        &suite,
        "bun",
        "kairos",
        &[
            ("package.json", BUN_PACKAGE),
            ("bun.lock", BUN_LOCK_ROOT_WITH_VERSION),
        ],
    );
    assert_eq!(planned_after(repo.path()), ["bun install"]);
}

#[test]
fn a_uv_lock_that_normalises_the_project_name_still_runs_uv_lock() {
    let suite = Suite::new("prepare-stage-uv-lock");
    let repo = repo_with(
        &suite,
        "uv",
        "My_Pkg",
        &[("pyproject.toml", UV_PYPROJECT), ("uv.lock", UV_LOCK)],
    );
    assert_eq!(planned_after(repo.path()), ["uv lock"]);
}

#[test]
fn a_cargo_workspace_version_still_runs_cargo_update() {
    let suite = Suite::new("prepare-stage-workspace-update");
    let repo = repo_with(
        &suite,
        "workspace",
        "demo",
        &[
            ("Cargo.toml", WORKSPACE_ROOT),
            ("member/Cargo.toml", WORKSPACE_MEMBER),
            ("Cargo.lock", WORKSPACE_LOCK),
        ],
    );
    assert_eq!(planned_after(repo.path()), ["cargo update --workspace"]);
}

const VIRTUAL_WORKSPACE_FILES: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/dep", "crates/app"]
            resolver = "3"

            [workspace.package]
            version = "0.0.0"
            edition = "2024"

            [workspace.dependencies]
            dep = { path = "crates/dep", version = "=0.0.0" }
        "#},
    ),
    (
        "crates/dep/Cargo.toml",
        indoc! {r#"
            [package]
            name = "dep"
            version.workspace = true
            edition.workspace = true
        "#},
    ),
    ("crates/dep/src/lib.rs", "pub const N: u32 = 1;\n"),
    (
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            dep.workspace = true
        "#},
    ),
    ("crates/app/src/lib.rs", "pub const M: u32 = dep::N;\n"),
    (
        "Cargo.lock",
        indoc! {r#"
            # This file is automatically @generated by Cargo.
            # It is not intended for manual editing.
            version = 4

            [[package]]
            name = "app"
            version = "0.0.0"
            dependencies = [
             "dep",
            ]

            [[package]]
            name = "dep"
            version = "0.0.0"
        "#},
    ),
];

fn write_virtual_cargo_workspace<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: app
                path: Cargo.toml
                prerelease: rc
                publisher: none
            patterns:
              dep-requirement:
                match: 'dep = { path = "crates/dep", version = "={version}" }'
                occurrences: once
                whole_line: true
            pins:
              - file: Cargo.toml
                package: app
                patterns:
                  - dep-requirement
        "#},
    );
    for (path, body) in VIRTUAL_WORKSPACE_FILES {
        repo.file(path, body);
    }
    repo.file(
        ".changeset/init.md",
        indoc! {"
            ---
            app: patch
            ---

            Initial release candidate.
        "},
    );
    repo.commit("init");
    repo
}

#[test]
fn cargo_workspace_pins_rewrite_before_cargo_update_workspace() {
    let suite = Suite::new("prepare-stage-workspace-pins");
    let repo = write_virtual_cargo_workspace(&suite, "workspace");

    let output = prepare(repo.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest = repo.root().read("Cargo.toml");
    assert!(
        manifest.contains(r#"dep = { path = "crates/dep", version = "=0.0.1-rc.1" }"#),
        "{manifest}"
    );
    let lock = repo.root().read("Cargo.lock");
    assert_eq!(
        lock.matches(r#"version = "0.0.1-rc.1""#).count(),
        2,
        "{lock}"
    );
}
