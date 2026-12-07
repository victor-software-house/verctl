use std::slice;

use indoc::indoc;
use verctl::bump::{FirstRelease, apply};
use verctl::config::Config;
use verctl::fragment::{Bump, parse_str};
use verctl::prepare;

use crate::common;
use crate::common::Suite;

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
