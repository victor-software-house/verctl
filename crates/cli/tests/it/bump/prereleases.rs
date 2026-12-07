use indoc::{formatdoc, indoc};
use verctl::bump::{FirstRelease, apply, apply_with};
use verctl::config::{Config, Prerelease};
use verctl::fragment::{Bump, parse_str};
use verctl::prepare;

use crate::common;
use crate::common::Suite;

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
    let major =
        apply_with("0.7.4", Bump::Major, FirstRelease::Patch, Some(&rc)).expect_err("major");
    let minor =
        apply_with("0.0.0", Bump::Minor, FirstRelease::Patch, Some(&rc)).expect_err("minor");
    insta::assert_snapshot!(
        formatdoc! {"
            major: {major:#}
            minor: {minor:#}
        "},
        @"
    major: 0.x refuses a major bump (current 0.7.4); use minor or wait for 1.0
    minor: 0.0.0 refuses a minor bump: a new package releases 0.0.1 first, from a patch fragment; set `first_minor: true` on the package to open at 0.1.0
    "
    );
    assert_eq!(
        apply_with("0.0.0", Bump::Minor, FirstRelease::Minor, Some(&rc)).expect("opened"),
        "0.1.0-rc.1"
    );
}

#[test]
fn a_prerelease_that_verctl_does_not_write_fails_naming_the_shape() {
    let rc = Prerelease::new("rc").expect("tag");
    let lines: Vec<String> = ["0.8.0-rc1", "0.8.0-rc.1.2", "0.8.0-RC.1", "0.8.0-1"]
        .into_iter()
        .map(|current| {
            let error = apply_with(current, Bump::Patch, FirstRelease::Patch, Some(&rc))
                .expect_err(current);
            format!("{current}: {error:#}")
        })
        .collect();
    insta::assert_snapshot!(lines.join("\n"), @"
    0.8.0-rc1: 0.8.0-rc1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape
    0.8.0-rc.1.2: 0.8.0-rc.1.2 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape
    0.8.0-RC.1: 0.8.0-RC.1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape
    0.8.0-1: 0.8.0-1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape
    ");
}

#[test]
fn a_tag_that_sorts_below_the_current_one_fails_naming_both_versions() {
    let beta = Prerelease::new("beta").expect("tag");
    let error =
        apply_with("0.8.0-rc.2", Bump::None, FirstRelease::Patch, Some(&beta)).expect_err("lower");
    insta::assert_snapshot!(format!("{error:#}"), @"0.8.0-beta.1 sorts below the current 0.8.0-rc.2; set `prerelease` to a tag that sorts above the current one, or remove it to release the stable version");
}

#[test]
fn a_tag_that_sorts_above_the_current_one_restarts_the_count() {
    let rc = Prerelease::new("rc").expect("tag");
    assert_eq!(
        apply_with("0.8.0-beta.2", Bump::Patch, FirstRelease::Patch, Some(&rc)).expect("rc"),
        "0.8.0-rc.1"
    );
}

/// A package no fragment names stays put when its manifest already carries a
/// counted prerelease and config omits `prerelease`, moves to the first
/// candidate under a newer static tag, and promotes only when explicitly
/// promoted.
#[test]
fn prepare_plans_a_package_with_no_fragment_out_of_a_prerelease() {
    let suite = Suite::new("bump-prerelease-no-fragment");
    let rows = [
        ("0.8.0-rc.2", "", None),
        (
            "0.8.0-beta.2",
            "prerelease: rc",
            Some(("0.8.0-beta.2", "0.8.0-rc.1")),
        ),
        ("0.8.0-rc.2", "prerelease: rc", None),
        ("0.8.0", "prerelease: rc", None),
    ];
    for (idx, (version, setting, expected)) in rows.into_iter().enumerate() {
        let root = suite.scenario(&format!("case-{idx}"));
        let path = common::write_config(
            &root,
            &formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    {setting}
            "},
        );
        root.file(
            "Cargo.toml",
            formatdoc! {r#"
                [package]
                name = "demo"
                version = "{version}"
            "#},
        );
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
    let suite = Suite::new("bump-uncountable-candidate");
    let rows = [
        ("0.8.0-rc1", "prerelease: rc"),
        ("0.8.0-rc.2", "prerelease: beta"),
    ];
    let mut lines = Vec::new();
    for (idx, (version, setting)) in rows.into_iter().enumerate() {
        let root = suite.scenario(&format!("case-{idx}"));
        let path = common::write_config(
            &root,
            &formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    {setting}
            "},
        );
        root.file(
            "Cargo.toml",
            formatdoc! {r#"
                [package]
                name = "demo"
                version = "{version}"
            "#},
        );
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
        lines.push(format!("{version}: {error:#}"));
    }
    insta::assert_snapshot!(lines.join("\n"), @"
    0.8.0-rc1: package demo: 0.8.0-rc1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape
    0.8.0-rc.2: package demo: 0.8.0-beta.1 sorts below the current 0.8.0-rc.2; set `prerelease` to a tag that sorts above the current one, or remove it to release the stable version
    ");
}

/// A package that no fragment names and whose version is not semver, such as a
/// date, is left out of the plan instead of failing it.
#[test]
fn prepare_leaves_a_package_with_a_version_that_is_not_semver_alone() {
    let suite = Suite::new("bump-non-semver-alone");
    let root = suite.scenario("dated");
    let path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
              - name: dated
                path: dated/Cargo.toml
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
    root.file(
        "dated/Cargo.toml",
        indoc! {r#"
            [package]
            name = "dated"
            version = "2026-11-11"
        "#},
    );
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
    let suite = Suite::new("bump-unnamed-placeholder");
    for (idx, setting) in ["", "prerelease: rc"].into_iter().enumerate() {
        let root = suite.scenario(&format!("case-{idx}"));
        let path = common::write_config(
            &root,
            &formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    {setting}
            "},
        );
        root.file(
            "Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.0.0-dev"
            "#},
        );
        let config = Config::load(&path).expect("config");
        let plan = prepare::plan(&config, &[], root.path()).expect("plan");
        assert!(plan.is_empty(), "{setting:?}: {plan:?}");
    }
}
