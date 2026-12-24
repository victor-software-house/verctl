mod drivers;
mod ecosystems;
mod first_release;
mod prereleases;
mod promote;

use indoc::indoc;
use verctl::bump::{FirstRelease, apply};
use verctl::config::Config;
use verctl::driver::Driver;
use verctl::fragment::{Bump, parse_str};
use verctl::prepare::{self, Step};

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
    let commands: Vec<String> = steps.iter().map(Step::command).collect();
    assert_eq!(commands, ["echo locked"]);
}
