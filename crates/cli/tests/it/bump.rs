//! Version bumps and `version`: bump rules, per-driver edits, and lockfile
//! follow-ups.

use std::{fs, slice};

use indoc::{formatdoc, indoc};
use tempfile::TempDir;
use verctl::bump::{FirstRelease, apply, apply_with};
use verctl::config::{Config, Prerelease};
use verctl::driver::{CommandSpec, Driver, Format};
use verctl::fragment::{Bump, parse_str};
use verctl::prepare;

use crate::common;

#[test]
fn patch_and_minor() {
    assert_eq!(
        apply("1.2.3", Bump::Patch, FirstRelease::Patch).expect("p"),
        "1.2.4"
    );
    assert_eq!(
        apply("1.2.3", Bump::Minor, FirstRelease::Patch).expect("m"),
        "1.3.0"
    );
    assert_eq!(
        apply("0.0.22", Bump::Patch, FirstRelease::Patch).expect("0p"),
        "0.0.23"
    );
    assert_eq!(
        apply("0.1.4", Bump::Minor, FirstRelease::Patch).expect("0m"),
        "0.2.0"
    );
}

#[test]
fn rejects_major_on_0x() {
    let error = apply("0.0.22", Bump::Major, FirstRelease::Patch).expect_err("major");
    assert!(format!("{error:#}").contains("0.x"), "{error:#}");
}

#[test]
fn major_on_1x() {
    assert_eq!(
        apply("1.4.2", Bump::Major, FirstRelease::Patch).expect("1"),
        "2.0.0"
    );
}

#[test]
fn a_stable_release_drops_the_prerelease_and_build() {
    assert_eq!(
        apply("1.2.3-rc.1+build5", Bump::Patch, FirstRelease::Patch).expect("p"),
        "1.2.3"
    );
    assert_eq!(
        apply("1.2.3-rc.1+build5", Bump::Minor, FirstRelease::Patch).expect("m"),
        "1.3.0"
    );
    assert_eq!(
        apply("1.4.2-beta.2+exp", Bump::Major, FirstRelease::Patch).expect("M"),
        "2.0.0"
    );
}

#[test]
fn none_releases_the_base_of_a_prerelease_when_prerelease_is_omitted() {
    assert_eq!(
        apply("1.2.3-rc.1+build5", Bump::None, FirstRelease::Patch).expect("none"),
        "1.2.3"
    );
}

#[test]
fn cargo_workspace_keeps_comments() {
    let raw = indoc! {r#"
        # keep me
        [workspace.package]
        version = "0.0.21" # pin
        edition = "2024"

        [workspace]
        members = ["crates/app"]
    "#};
    let driver = Driver::cargo().expect("cargo");
    let next = driver.write(raw, "0.0.22").expect("write");
    assert!(next.contains("# keep me"), "{next}");
    assert!(next.contains("# pin"), "{next}");
    assert!(next.contains(r#"edition = "2024""#), "{next}");
    assert!(!next.contains(r#"members = ["other"]"#), "{next}");
    assert_eq!(driver.read(&next).expect("read"), "0.0.22");
}

#[test]
fn cargo_package_table() {
    let raw = indoc! {r#"
        [package]
        name = "demo"
        version = "1.0.0"
    "#};
    let driver = Driver::cargo().expect("cargo");
    let next = driver.write(raw, "1.0.1").expect("write");
    assert_eq!(driver.read(&next).expect("read"), "1.0.1");
    assert!(next.contains(r#"name = "demo""#));
}

#[test]
fn npm_replaces_only_the_version_string() {
    let raw = indoc! {r#"
        {
          "name": "@scope/pkg",
          "version": "2.0.0",
          "private": true
        }
    "#};
    let next = Driver::npm()
        .expect("npm")
        .write(raw, "2.1.0")
        .expect("write");
    assert_eq!(
        next,
        indoc! {r#"
            {
              "name": "@scope/pkg",
              "version": "2.1.0",
              "private": true
            }
        "#}
    );
}

#[test]
fn prepare_fails_closed_on_unknown_package() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: known
                path: Cargo.toml
        "},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "known"
            version = "0.1.0"
        "#},
    )
    .expect("cargo");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            ghost: patch
            ---

            Nope.
        "},
        "ghost.md",
    )
    .expect("frag");
    let error = prepare::plan(&config, &[fragment], root.path()).expect_err("unknown");
    assert!(format!("{error:#}").contains("ghost"), "{error:#}");
}

#[test]
fn prepare_applies_max_bump_across_fragments() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.2.3"
        "#},
    )
    .expect("cargo");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let patch = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Fix.
        "},
        "a.md",
    )
    .expect("p");
    let minor = parse_str(
        indoc! {"
            ---
            demo: minor
            ---

            Feat.
        "},
        "b.md",
    )
    .expect("m");
    let plan = prepare::plan(&config, &[patch, minor], root.path()).expect("plan");
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].from, "1.2.3");
    assert_eq!(plan[0].to, "1.3.0");
    prepare::apply_plan(&plan).expect("apply");
    let steps = prepare::steps(&plan, None, root.path());
    assert!(steps.is_empty(), "{steps:?}");
    let after = fs::read_to_string(root.path().join("Cargo.toml")).expect("read");
    assert!(after.contains(r#"version = "1.3.0""#));
}

#[test]
fn declared_toml_keys_are_the_same_as_cargo() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            drivers:
              crate:
                format: toml
                keys: [package.version]
                after: echo locked

            packages:
              - name: demo
                path: Cargo.toml
                driver: crate
        "},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    )
    .expect("cargo");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].to, "1.0.1");
    prepare::apply_plan(&plan).expect("apply");
    let steps = prepare::steps(&plan, None, root.path());
    let commands: Vec<String> = steps.iter().map(prepare::Step::command).collect();
    assert_eq!(commands, ["echo locked"]);
}

#[test]
fn detects_bun_from_lockfile() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: app
                path: package.json
        "},
    );
    fs::write(
        root.path().join("package.json"),
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    )
    .expect("pkg");
    fs::write(root.path().join("bun.lock"), "{}\n").expect("lock");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), Some("bun install"));
}

#[test]
fn a_cargo_lock_asks_for_the_narrowest_refresh() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: app
                path: Cargo.toml
        "},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "app"
            version = "1.0.0"
        "#},
    )
    .expect("manifest");
    fs::write(root.path().join("Cargo.lock"), "version = 4\n").expect("lock");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    // `generate-lockfile` would re-resolve the whole graph and move
    // dependencies the bump never touched.
    assert_eq!(plan[0].driver.after(), Some("cargo update --workspace"));
}

#[test]
fn no_cargo_lock_asks_for_nothing() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: app
                path: Cargo.toml
        "},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "app"
            version = "1.0.0"
        "#},
    )
    .expect("manifest");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), None);
}

#[test]
fn detects_pnpm_from_lockfile() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: app
                path: package.json
        "},
    );
    fs::write(
        root.path().join("package.json"),
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    )
    .expect("pkg");
    fs::write(root.path().join("pnpm-lock.yaml"), "lockfileVersion: '9'\n").expect("lock");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), Some("pnpm install"));
}

#[test]
fn package_after_overrides_detection() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: app
                path: package.json
                after: mise run install
        "},
    );
    fs::write(
        root.path().join("package.json"),
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    )
    .expect("pkg");
    fs::write(root.path().join("bun.lock"), "{}\n").expect("lock");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), Some("mise run install"));
}

#[test]
fn json_write_follows_the_full_key_path() {
    let raw = indoc! {r#"
        {
          "version": "2.0.0",
          "workspaces": {
            "app": {
              "version": "2.0.0"
            }
          }
        }
    "#};
    let driver = Driver::Path {
        format: Format::Json,
        keys: vec!["workspaces.app.version".into()],
        after: None,
    };
    let next = driver.write(raw, "2.1.0").expect("write");
    assert!(next.contains(r#""version": "2.1.0""#), "{next}");
    assert_eq!(next.matches(r#""2.0.0""#).count(), 1, "{next}");
    assert_eq!(next.matches(r#""2.1.0""#).count(), 1, "{next}");
    assert_eq!(driver.read(&next).expect("read"), "2.1.0");
}

#[test]
fn argv_driver_reads_and_writes_without_a_shell() {
    let driver = Driver::Command {
        read: CommandSpec::Argv(vec!["tr".into(), "-d".into(), "\n".into()]),
        write: CommandSpec::Argv(vec!["printenv".into(), "VERCTL_VERSION".into()]),
        after: None,
    };
    assert_eq!(driver.read("1.2.3\n").expect("read"), "1.2.3");
    assert_eq!(
        driver.write("1.2.3\n", "1.2.4").expect("write").trim(),
        "1.2.4"
    );
}

#[test]
fn argv_write_driver_does_not_deadlock_on_large_stdin() {
    let driver = Driver::Command {
        read: CommandSpec::Argv(vec!["tr".into(), "-d".into(), "\n".into()]),
        write: CommandSpec::Argv(vec!["cat".into()]),
        after: None,
    };
    let payload = format!("{}\n", "x".repeat(200_000));
    let out = driver.write(&payload, "9.9.9").expect("write");
    assert_eq!(out, payload);
}

#[test]
fn a_new_package_takes_a_patch() {
    assert_eq!(
        apply("0.0.0", Bump::Patch, FirstRelease::Patch).expect("p"),
        "0.0.1"
    );
}

#[test]
fn a_new_package_refuses_minor_and_major() {
    for bump in [Bump::Minor, Bump::Major] {
        let error = apply("0.0.0", bump, FirstRelease::Patch).expect_err("refused");
        let message = format!("{error:#}");
        assert!(message.contains("0.0.0 refuses"), "{message}");
        assert!(message.contains("first_minor"), "{message}");
    }
}

#[test]
fn a_pre_release_of_0_0_0_is_still_new() {
    let error = apply("0.0.0-alpha.1", Bump::Minor, FirstRelease::Patch).expect_err("refused");
    assert!(format!("{error:#}").contains("first_minor"), "{error:#}");
}

#[test]
fn first_minor_opens_a_new_package_at_0_1_0() {
    assert_eq!(
        apply("0.0.0", Bump::Minor, FirstRelease::Minor).expect("m"),
        "0.1.0"
    );
    let error = apply("0.0.0", Bump::Major, FirstRelease::Minor).expect_err("major");
    assert!(format!("{error:#}").contains("0.x"), "{error:#}");
}

#[test]
fn none_leaves_a_new_package_alone() {
    assert_eq!(
        apply("0.0.0", Bump::None, FirstRelease::Patch).expect("none"),
        "0.0.0"
    );
}

#[test]
fn the_first_release_rule_ends_at_0_0_1() {
    assert_eq!(
        apply("0.0.1", Bump::Minor, FirstRelease::Patch).expect("m"),
        "0.1.0"
    );
}

#[test]
fn prepare_reads_first_minor_from_the_package() {
    let root = TempDir::new().expect("tmp");
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
        "#},
    )
    .expect("cargo");
    let minor = parse_str(
        indoc! {"
            ---
            demo: minor
            ---

            First.
        "},
        "first.md",
    )
    .expect("m");
    let path = common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let config = Config::load(&path).expect("load");
    let error = prepare::plan(&config, slice::from_ref(&minor), root.path()).expect_err("refused");
    assert!(format!("{error:#}").contains("package demo"), "{error:#}");
    let path = common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                first_minor: true
        "},
    );
    let config = Config::load(&path).expect("load");
    let plan = prepare::plan(&config, &[minor], root.path()).expect("plan");
    assert_eq!(plan[0].to, "0.1.0");
}

/// The stock driver for `pyproject.toml` moves `project.version` and nothing
/// else, comments and layout included.
#[test]
fn pyproject_changes_only_the_version() {
    let raw = indoc! {r#"
        [project]
        name = "demo"
        version = "0.3.1" # released by verctl
        dependencies = ["httpx>=0.27"]

        [tool.uv]
        dev-dependencies = []
    "#};
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: pyproject.toml
                publisher: none
        "},
    );
    fs::write(root.path().join("pyproject.toml"), raw).expect("pyproject");
    fs::write(root.path().join("uv.lock"), "version = 1\n").expect("lock");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(
        (plan[0].from.as_str(), plan[0].to.as_str()),
        ("0.3.1", "0.3.2")
    );
    assert_eq!(plan[0].driver.after(), Some("uv lock"));
    prepare::apply_plan(&plan).expect("apply");
    assert_eq!(
        fs::read_to_string(root.path().join("pyproject.toml")).expect("read"),
        raw.replace(r#""0.3.1""#, r#""0.3.2""#)
    );
}

/// A version the build backend computes is not verctl's to bump, so the
/// plan stops and says what would make it so.
#[test]
fn a_dynamic_python_version_fails_the_plan() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: pyproject.toml
                publisher: none
        "},
    );
    fs::write(
        root.path().join("pyproject.toml"),
        indoc! {r#"
            [project]
            name = "demo"
            dynamic = ["version"]
        "#},
    )
    .expect("pyproject");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let error = prepare::plan(&config, &[fragment], root.path()).expect_err("dynamic");
    let message = format!("{error:#}");
    for word in ["demo", "project.dynamic", "VERSION"] {
        assert!(message.contains(word), "{word}: {message}");
    }
}

/// Plan and apply one `bump` fragment for `demo`, whose version lives in
/// `module`, a `go.mod`; returns the plan and the file afterwards. Only the
/// plan and its writes return an error, so a test that expects one cannot
/// pass on a broken fixture.
fn bump_go_module(module: &str, bump: &str) -> anyhow::Result<(Vec<prepare::PlanEntry>, String)> {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: go.mod
        "},
    );
    fs::write(root.path().join("go.mod"), module).expect("go.mod");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = formatdoc! {"
        ---
        demo: {bump}
        ---

        Change.
    "};
    let fragment = parse_str(&fragment, "a.md").expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path())?;
    prepare::apply_plan(&plan)?;
    let after = fs::read_to_string(root.path().join("go.mod")).expect("read");
    Ok((plan, after))
}

#[test]
fn a_go_module_bumps_its_module_line() {
    let module = indoc! {"
        module example.com/demo // v0.4.0

        go 1.25
    "};
    let (plan, after) = bump_go_module(module, "patch").expect("plan");
    assert_eq!(
        (plan[0].from.as_str(), plan[0].to.as_str()),
        ("0.4.0", "0.4.1")
    );
    assert_eq!(plan[0].driver.after(), None);
    assert_eq!(after, module.replace("// v0.4.0", "// v0.4.1"));
}

#[test]
fn a_go_module_with_no_comment_starts_at_0_0_0() {
    let (plan, after) = bump_go_module(
        indoc! {"
            module example.com/demo

            go 1.25
        "},
        "patch",
    )
    .expect("plan");
    assert_eq!(plan[0].to, "0.0.1");
    assert_eq!(
        after,
        indoc! {"
            module example.com/demo // v0.0.1

            go 1.25
        "}
    );
}

/// The plan refuses before anything is written, so `version --dry-run`
/// refuses too.
#[test]
fn a_go_major_needs_the_module_path() {
    let error = bump_go_module("module example.com/demo // v1.4.0\n", "major").expect_err("v2");
    assert!(
        format!("{error:#}").contains("example.com/demo/v2"),
        "{error:#}"
    );
    let (plan, _) =
        bump_go_module("module example.com/demo/v2 // v2.1.0\n", "patch").expect("plan");
    assert_eq!(plan[0].to, "2.1.1");
}

/// Plan and apply one `patch` fragment for `templates`, whose version lives
/// in `VERSION`; `None` leaves the file missing. Returns the plan and the
/// file afterwards. Only the plan and its writes return an error, as in
/// [`bump_go_module`].
fn bump_version_file(raw: Option<&str>) -> anyhow::Result<(Vec<prepare::PlanEntry>, String)> {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: templates
                path: VERSION
        "},
    );
    if let Some(raw) = raw {
        fs::write(root.path().join("VERSION"), raw).expect("VERSION");
    }
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            templates: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path())?;
    prepare::apply_plan(&plan)?;
    let after = fs::read_to_string(root.path().join("VERSION")).expect("read");
    Ok((plan, after))
}

#[test]
fn a_version_file_holds_only_the_version() {
    let (plan, after) = bump_version_file(Some("0.0.75\n")).expect("plan");
    assert_eq!(
        (plan[0].from.as_str(), plan[0].to.as_str()),
        ("0.0.75", "0.0.76")
    );
    assert_eq!(after, "0.0.76\n");
    let (_, after) = bump_version_file(Some("1.2.3")).expect("no newline");
    assert_eq!(after, "1.2.4\n");
}

#[test]
fn a_missing_version_file_starts_at_0_0_0() {
    let (plan, after) = bump_version_file(None).expect("plan");
    assert_eq!(plan[0].from, "0.0.0");
    assert_eq!(after, "0.0.1\n");
}

#[test]
fn a_version_file_with_more_than_a_version_fails() {
    for raw in [
        "version 1.2.3\n",
        indoc! {"
            1.2.3
            notes
        "},
    ] {
        let error = bump_version_file(Some(raw)).expect_err(raw);
        assert!(format!("{error:#}").contains("VERSION"), "{raw}: {error:#}");
    }
}

/// A `VERSION` path whose directory is missing is a wrong path, so it is never
/// a new package. The plan fails before `version` writes anything.
#[test]
fn a_version_file_in_a_missing_directory_fails() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: setup
                path: actions/setup/VERSION
        "},
    );
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            setup: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let error = prepare::plan(&config, &[fragment], root.path()).expect_err("plan");
    let message = format!("{error:#}");
    assert!(message.contains("package setup"), "{message}");
    assert!(message.contains("actions/setup/VERSION"), "{message}");
}

/// A reusable workflow is a package of one file: `marker: true` moves its one
/// `# version:` line and nothing else, and needs no publisher.
#[test]
fn a_marker_line_versions_a_single_file() {
    let root = TempDir::new().expect("tmp");
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: ci
                path: .github/workflows/ci.yml
                marker: true
                changelog: .github/workflows/ci.CHANGELOG.md
        "},
    );
    let workflow = indoc! {"
        # version: 1.2.0
        name: CI
        on:
          workflow_call:
    "};
    fs::create_dir_all(root.path().join(".github/workflows")).expect("dir");
    fs::write(root.path().join(".github/workflows/ci.yml"), workflow).expect("workflow");
    let config = Config::load(&root.path().join(common::TEST_CONFIG_FILE)).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            ci: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].to, "1.2.1");
    prepare::apply_plan(&plan).expect("apply");
    assert_eq!(
        fs::read_to_string(root.path().join(".github/workflows/ci.yml")).expect("read"),
        workflow.replace("1.2.0", "1.2.1")
    );
}

/// One line of the design's table of next versions.
struct Row {
    current: &'static str,
    bump: Bump,
    prerelease: Option<&'static str>,
    next: &'static str,
}

#[test]
fn the_next_version_follows_the_design_table() {
    let rows = [
        Row {
            current: "0.7.4",
            bump: Bump::Minor,
            prerelease: Some("rc"),
            next: "0.8.0-rc.1",
        },
        Row {
            current: "0.8.0-rc.1",
            bump: Bump::Patch,
            prerelease: Some("rc"),
            next: "0.8.0-rc.2",
        },
        Row {
            current: "0.8.0-rc.2",
            bump: Bump::Minor,
            prerelease: Some("rc"),
            next: "0.8.0-rc.3",
        },
        Row {
            current: "1.2.3",
            bump: Bump::Patch,
            prerelease: Some("rc"),
            next: "1.2.4-rc.1",
        },
        Row {
            current: "1.2.4-rc.1",
            bump: Bump::Minor,
            prerelease: Some("rc"),
            next: "1.3.0-rc.1",
        },
        Row {
            current: "1.3.0-rc.1",
            bump: Bump::Major,
            prerelease: Some("rc"),
            next: "2.0.0-rc.1",
        },
        Row {
            current: "0.8.0-beta.2",
            bump: Bump::None,
            prerelease: Some("rc"),
            next: "0.8.0-rc.1",
        },
        Row {
            current: "0.8.0-rc.2",
            bump: Bump::None,
            prerelease: None,
            next: "0.8.0",
        },
        Row {
            current: "1.3.0-rc.2",
            bump: Bump::Major,
            prerelease: None,
            next: "2.0.0",
        },
    ];
    for row in rows {
        let tag = row.prerelease.map(|tag| Prerelease::new(tag).expect("tag"));
        let next = apply_with(row.current, row.bump, FirstRelease::Patch, tag.as_ref())
            .expect(row.current);
        assert_eq!(next, row.next, "{} {:?}", row.current, row.bump);
    }
}

#[test]
fn a_candidate_stays_when_nothing_is_pending() {
    let rc = Prerelease::new("rc").expect("tag");
    for current in ["0.8.0", "0.8.0-rc.2"] {
        assert_eq!(
            apply_with(current, Bump::None, FirstRelease::Patch, Some(&rc)).expect(current),
            current
        );
    }
}

#[test]
fn a_candidate_keeps_the_refusals_of_a_stable_release() {
    let rc = Prerelease::new("rc").expect("tag");
    let error =
        apply_with("0.7.4", Bump::Major, FirstRelease::Patch, Some(&rc)).expect_err("major");
    assert!(
        format!("{error:#}").contains("0.x refuses a major"),
        "{error:#}"
    );
    let error =
        apply_with("0.0.0", Bump::Minor, FirstRelease::Patch, Some(&rc)).expect_err("minor");
    let message = format!("{error:#}");
    assert!(message.contains("0.0.0 refuses"), "{message}");
    assert!(message.contains("first_minor"), "{message}");
    assert_eq!(
        apply_with("0.0.0", Bump::Minor, FirstRelease::Minor, Some(&rc)).expect("opened"),
        "0.1.0-rc.1"
    );
}

#[test]
fn a_prerelease_that_verctl_does_not_write_fails_naming_the_shape() {
    let rc = Prerelease::new("rc").expect("tag");
    for current in ["0.8.0-rc1", "0.8.0-rc.1.2", "0.8.0-RC.1", "0.8.0-1"] {
        let error =
            apply_with(current, Bump::Patch, FirstRelease::Patch, Some(&rc)).expect_err(current);
        let message = format!("{error:#}");
        assert!(message.contains(current), "{message}");
        assert!(message.contains("`<tag>.<count>`"), "{message}");
        assert!(message.contains("0.8.0-rc.2"), "{message}");
    }
}

#[test]
fn a_tag_that_sorts_below_the_current_one_fails_naming_both_versions() {
    let beta = Prerelease::new("beta").expect("tag");
    let error =
        apply_with("0.8.0-rc.2", Bump::None, FirstRelease::Patch, Some(&beta)).expect_err("lower");
    let message = format!("{error:#}");
    assert!(message.contains("0.8.0-rc.2"), "{message}");
    assert!(message.contains("0.8.0-beta.1"), "{message}");
}

#[test]
fn a_tag_that_sorts_above_the_current_one_restarts_the_count() {
    let rc = Prerelease::new("rc").expect("tag");
    assert_eq!(
        apply_with("0.8.0-beta.2", Bump::Patch, FirstRelease::Patch, Some(&rc)).expect("rc"),
        "0.8.0-rc.1"
    );
}

/// A package no fragment names is planned when its version is a prerelease:
/// the stable release when `prerelease` is omitted, the first candidate under
/// the new tag when it names another tag, and nothing when it names the same
/// tag.
#[test]
fn prepare_plans_a_package_with_no_fragment_out_of_a_prerelease() {
    let rows = [
        ("0.8.0-rc.2", "", Some(("0.8.0-rc.2", "0.8.0"))),
        (
            "0.8.0-beta.2",
            "prerelease: rc",
            Some(("0.8.0-beta.2", "0.8.0-rc.1")),
        ),
        ("0.8.0-rc.2", "prerelease: rc", None),
        ("0.8.0", "prerelease: rc", None),
    ];
    for (version, setting, expected) in rows {
        let root = TempDir::new().expect("tmp");
        let path = common::write_config(
            root.path(),
            &formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    {setting}
            "},
        );
        fs::write(
            root.path().join("Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "demo"
                version = "{version}"
            "#},
        )
        .expect("cargo");
        let config = Config::load(&path).expect("load");
        let plan = prepare::plan(&config, &[], root.path()).expect("plan");
        let planned: Vec<(&str, &str)> = plan
            .iter()
            .map(|entry| (entry.from.as_str(), entry.to.as_str()))
            .collect();
        assert_eq!(
            planned,
            expected.into_iter().collect::<Vec<_>>(),
            "{version} {setting}"
        );
        assert!(plan.iter().all(|entry| entry.bump == Bump::None));
    }
}

/// `0.8.0-rc1` and a lower tag fail the plan, each naming both versions.
#[test]
fn prepare_fails_a_package_whose_candidate_cannot_be_counted_on() {
    let rows = [
        ("0.8.0-rc1", "prerelease: rc", ["0.8.0-rc1", "0.8.0-rc.2"]),
        (
            "0.8.0-rc.2",
            "prerelease: beta",
            ["0.8.0-rc.2", "0.8.0-beta.1"],
        ),
    ];
    for (version, setting, named) in rows {
        let root = TempDir::new().expect("tmp");
        let path = common::write_config(
            root.path(),
            &formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    {setting}
            "},
        );
        fs::write(
            root.path().join("Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "demo"
                version = "{version}"
            "#},
        )
        .expect("cargo");
        let config = Config::load(&path).expect("load");
        let fragment = parse_str(
            indoc! {"
                ---
                demo: patch
                ---

                Patch.
            "},
            "a.md",
        )
        .expect("fragment");
        let error = prepare::plan(&config, &[fragment], root.path()).expect_err(version);
        let message = format!("{error:#}");
        for version in named {
            assert!(message.contains(version), "{message}");
        }
        assert!(message.contains("package demo"), "{message}");
    }
}

/// A package that no fragment names and whose version is not semver, such as a
/// date, is left out of the plan instead of failing it.
#[test]
fn prepare_leaves_a_package_with_a_version_that_is_not_semver_alone() {
    let root = TempDir::new().expect("tmp");
    let path = common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
              - name: dated
                path: dated/Cargo.toml
        "},
    );
    fs::create_dir_all(root.path().join("dated")).expect("dir");
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    )
    .expect("cargo");
    fs::write(
        root.path().join("dated/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "dated"
            version = "2026-11-11"
        "#},
    )
    .expect("dated");
    let config = Config::load(&path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("fragment");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    let names: Vec<&str> = plan.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["demo"]);
}

/// `0.0.0` is the placeholder no release carries, so a prerelease of it never
/// keeps that base: the bump moves it to the first release.
#[test]
fn a_prerelease_of_the_placeholder_moves_to_the_first_release() {
    let rc = Prerelease::new("rc").expect("tag");
    assert_eq!(
        apply("0.0.0-alpha.1", Bump::Patch, FirstRelease::Patch).expect("patch"),
        "0.0.1"
    );
    assert_eq!(
        apply("0.0.0-alpha.1", Bump::Minor, FirstRelease::Minor).expect("first minor"),
        "0.1.0"
    );
    assert_eq!(
        apply_with("0.0.0-rc.1", Bump::Patch, FirstRelease::Patch, Some(&rc)).expect("candidate"),
        "0.0.1-rc.1"
    );
}

/// A prerelease of `0.0.0` that no fragment names is a package that has not
/// released, with or without `prerelease`, so the plan leaves it alone.
#[test]
fn prepare_leaves_an_unnamed_placeholder_alone() {
    for setting in ["", "prerelease: rc"] {
        let root = TempDir::new().expect("tmp");
        let path = common::write_config(
            root.path(),
            &formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    {setting}
            "},
        );
        fs::write(
            root.path().join("Cargo.toml"),
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.0.0-dev"
            "#},
        )
        .expect("cargo");
        let config = Config::load(&path).expect("config");
        let plan = prepare::plan(&config, &[], root.path()).expect("plan");
        assert!(plan.is_empty(), "{setting:?}: {plan:?}");
    }
}
