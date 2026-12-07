use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl::bump::{FirstRelease, apply, apply_with};
use verctl::config::{Config, Prerelease};
use verctl::fragment::{Bump, parse_str};
use verctl::prepare;

use crate::common;
use crate::common::Suite;

#[rstest]
#[case::open_rc_from_0x_minor("0.7.4", Bump::Minor, Some("rc"), "0.8.0-rc.1")]
#[case::increment_rc_on_patch("0.8.0-rc.1", Bump::Patch, Some("rc"), "0.8.0-rc.2")]
#[case::increment_rc_on_minor("0.8.0-rc.2", Bump::Minor, Some("rc"), "0.8.0-rc.3")]
#[case::open_rc_from_1x_patch("1.2.3", Bump::Patch, Some("rc"), "1.2.4-rc.1")]
#[case::escalate_rc_patch_to_minor("1.2.4-rc.1", Bump::Minor, Some("rc"), "1.3.0-rc.1")]
#[case::escalate_rc_minor_to_major("1.3.0-rc.1", Bump::Major, Some("rc"), "2.0.0-rc.1")]
#[case::advance_prerelease_tag("0.8.0-beta.2", Bump::None, Some("rc"), "0.8.0-rc.1")]
#[case::promote_rc_with_no_bump("0.8.0-rc.2", Bump::None, None, "0.8.0")]
#[case::promote_rc_with_major("1.3.0-rc.2", Bump::Major, None, "2.0.0")]
fn the_next_version_follows_the_design_table(
    #[case] current: &str,
    #[case] bump: Bump,
    #[case] prerelease: Option<&str>,
    #[case] expected: &str,
) {
    let tag = prerelease.map(|tag| Prerelease::new(tag).expect("tag"));
    let next = apply_with(current, bump, FirstRelease::Patch, tag.as_ref()).expect(current);
    assert_eq!(next, expected, "{current} {bump:?}");
}

#[rstest]
#[case::stable("0.8.0")]
#[case::existing_rc("0.8.0-rc.2")]
fn a_candidate_stays_when_nothing_is_pending(#[case] current: &str) {
    let rc = Prerelease::new("rc").expect("tag");
    assert_eq!(
        apply_with(current, Bump::None, FirstRelease::Patch, Some(&rc)).expect(current),
        current
    );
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

#[rstest]
#[case::missing_dot(
    "0.8.0-rc1",
    "0.8.0-rc1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape"
)]
#[case::extra_segment(
    "0.8.0-rc.1.2",
    "0.8.0-rc.1.2 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape"
)]
#[case::uppercase_tag(
    "0.8.0-RC.1",
    "0.8.0-RC.1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape"
)]
#[case::numeric_only(
    "0.8.0-1",
    "0.8.0-1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape"
)]
fn a_prerelease_that_verctl_does_not_write_fails_naming_the_shape(
    #[case] current: &str,
    #[case] expected: &str,
) {
    let rc = Prerelease::new("rc").expect("tag");
    let error =
        apply_with(current, Bump::Patch, FirstRelease::Patch, Some(&rc)).expect_err(current);
    assert_eq!(format!("{error:#}"), expected);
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
#[rstest]
#[case::rc_without_setting("rc-omitted", "0.8.0-rc.2", "", None)]
#[case::beta_advances_to_rc(
    "beta-to-rc",
    "0.8.0-beta.2",
    "prerelease: rc",
    Some(("0.8.0-beta.2", "0.8.0-rc.1"))
)]
#[case::rc_with_same_setting("rc-same", "0.8.0-rc.2", "prerelease: rc", None)]
#[case::stable_with_rc_setting("stable-rc", "0.8.0", "prerelease: rc", None)]
fn prepare_plans_a_package_with_no_fragment_out_of_a_prerelease(
    #[case] case_name: &str,
    #[case] version: &str,
    #[case] setting: &str,
    #[case] expected: Option<(&str, &str)>,
) {
    let suite = Suite::new(&format!("bump-prerelease-no-fragment-{case_name}"));
    let root = suite.scenario(case_name);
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

/// `0.8.0-rc1` and a lower tag fail the plan, each naming both versions.
#[rstest]
#[case::uncountable_shape(
    "uncountable",
    "0.8.0-rc1",
    "prerelease: rc",
    "package demo: 0.8.0-rc1 has a prerelease verctl cannot count from; verctl writes `<tag>.<count>`, such as 0.8.0-rc.2: change the version in the manifest to that shape"
)]
#[case::lower_tag(
    "lower-tag",
    "0.8.0-rc.2",
    "prerelease: beta",
    "package demo: 0.8.0-beta.1 sorts below the current 0.8.0-rc.2; set `prerelease` to a tag that sorts above the current one, or remove it to release the stable version"
)]
fn prepare_fails_a_package_whose_candidate_cannot_be_counted_on(
    #[case] case_name: &str,
    #[case] version: &str,
    #[case] setting: &str,
    #[case] expected: &str,
) {
    let suite = Suite::new(&format!("bump-uncountable-candidate-{case_name}"));
    let root = suite.scenario(case_name);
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
    assert_eq!(format!("{error:#}"), expected);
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
#[rstest]
#[case::without_prerelease("none", "")]
#[case::with_rc("rc", "prerelease: rc")]
fn prepare_leaves_an_unnamed_placeholder_alone(#[case] case_name: &str, #[case] setting: &str) {
    let suite = Suite::new(&format!("bump-unnamed-placeholder-{case_name}"));
    let root = suite.scenario(case_name);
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
