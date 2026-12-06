//! Version bumps and `version`: bump rules, per-driver edits, and lockfile
//! follow-ups.

mod ecosystems;
mod prereleases;

use std::slice;

use indoc::indoc;
use verctl::bump::{FirstRelease, apply};
use verctl::config::Config;
use verctl::driver::{CommandSpec, Driver, Format};
use verctl::fragment::{Bump, parse_str};
use verctl::prepare;

use crate::common;
use crate::common::Suite;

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
    assert_eq!(
        next,
        indoc! {r#"
            # keep me
            [workspace.package]
            version = "0.0.22" # pin
            edition = "2024"

            [workspace]
            members = ["crates/app"]
        "#}
    );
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
    let suite = Suite::new("bump-unknown-package");
    let root = suite.scenario("unknown");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: known
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "known"
            version = "0.1.0"
        "#},
    );
    let config = Config::load(&config_path).expect("load");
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
    let suite = Suite::new("bump-max-across-fragments");
    let root = suite.scenario("max");
    let config_path = common::write_config(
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
            version = "1.2.3"
        "#},
    );
    let config = Config::load(&config_path).expect("load");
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
    let after = root.read("Cargo.toml");
    assert!(after.contains(r#"version = "1.3.0""#));
}

#[test]
fn declared_toml_keys_are_the_same_as_cargo() {
    let suite = Suite::new("bump-declared-toml-keys");
    let root = suite.scenario("toml");
    let config_path = common::write_config(
        &root,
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
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    let config = Config::load(&config_path).expect("load");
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
    let suite = Suite::new("bump-detects-bun");
    let root = suite.scenario("bun");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: package.json
        "},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    );
    root.file("bun.lock", "{}\n");
    let config = Config::load(&config_path).expect("load");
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
    let suite = Suite::new("bump-cargo-lock");
    let root = suite.scenario("cargo");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "1.0.0"
        "#},
    );
    root.file("Cargo.lock", "version = 4\n");
    let config = Config::load(&config_path).expect("load");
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
    let suite = Suite::new("bump-no-cargo-lock");
    let root = suite.scenario("cargo");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "1.0.0"
        "#},
    );
    let config = Config::load(&config_path).expect("load");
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
    let suite = Suite::new("bump-detects-pnpm");
    let root = suite.scenario("pnpm");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: package.json
        "},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    );
    root.file("pnpm-lock.yaml", "lockfileVersion: '9'\n");
    let config = Config::load(&config_path).expect("load");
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
    let suite = Suite::new("bump-after-override");
    let root = suite.scenario("override");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: package.json
                after: mise run install
        "},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    );
    root.file("bun.lock", "{}\n");
    let config = Config::load(&config_path).expect("load");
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
    let lines: Vec<String> = [Bump::Minor, Bump::Major]
        .into_iter()
        .map(|bump| {
            let error = apply("0.0.0", bump, FirstRelease::Patch).expect_err("refused");
            format!("{bump:?}: {error:#}")
        })
        .collect();
    insta::assert_snapshot!(lines.join("\n"), @"
    Minor: 0.0.0 refuses a minor bump: a new package releases 0.0.1 first, from a patch fragment; set `first_minor: true` on the package to open at 0.1.0
    Major: 0.0.0 refuses a major bump: a new package releases 0.0.1 first, from a patch fragment; set `first_minor: true` on the package to open at 0.1.0
    ");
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
    let suite = Suite::new("bump-first-minor");
    let root = suite.scenario("first-minor");
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
        "#},
    );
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
        &root,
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
        &root,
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
