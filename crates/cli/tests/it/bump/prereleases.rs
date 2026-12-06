use indoc::{formatdoc, indoc};
use verctl::bump::{FirstRelease, apply, apply_with, current_prerelease};
use verctl::config::{Config, Prerelease};
use verctl::fragment::{Bump, PrereleaseIntent, parse_str};
use verctl::prepare;
use verctl::prepare::{Overrides, VersionAction};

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

/// Fragment prerelease suffixes (`<bump>-<tag>`, `patch!-tag`, `promote`)
/// parse into `PrereleaseIntent` and reject non-letter tags.
#[test]
fn fragment_prerelease_directives_parse_and_reject_bad_tags() {
    assert_eq!(
        current_prerelease("0.8.0-rc.2")
            .as_ref()
            .map(Prerelease::as_str),
        Some("rc")
    );
    assert_eq!(current_prerelease("0.8.0"), None);
    assert_eq!(current_prerelease("0.0.0-rc.1"), None);
    assert_eq!(current_prerelease("0.8.0-rc1"), None);

    let parsed = parse_str(
        indoc! {"
            ---
            core: minor-rc
            cli: patch!-beta
            extra: promote
            ---

            Start and promote.
        "},
        "mix.md",
    )
    .expect("parse");
    assert_eq!(parsed.packages[0].bump, Bump::Patch);
    assert!(parsed.packages[0].breaking);
    assert_eq!(
        parsed.packages[0].prerelease,
        Some(PrereleaseIntent::Tag(
            Prerelease::new("beta").expect("beta")
        ))
    );
    assert_eq!(parsed.packages[1].bump, Bump::Minor);
    assert_eq!(
        parsed.packages[1].prerelease,
        Some(PrereleaseIntent::Tag(Prerelease::new("rc").expect("rc")))
    );
    assert_eq!(parsed.packages[2].bump, Bump::None);
    assert_eq!(
        parsed.packages[2].prerelease,
        Some(PrereleaseIntent::Promote)
    );
    let bad_tag = parse_str(
        indoc! {"
            ---
            core: minor-rc1
            ---

            Bad tag.
        "},
        "bad.md",
    )
    .expect_err("bad tag");
    assert_eq!(
        format!("{bad_tag:#}"),
        r#"bad.md: core: "minor-rc1": prerelease tag "rc1": a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals"#
    );
}

/// Without `prerelease` in config, a counted prerelease manifest continues its
/// active tag on fragments, `--promote --package` scopes promotion,
/// conflicting intents fail, and static `prerelease` pins refuse promotion.
#[test]
fn manifest_carried_prerelease_continues_promotes_and_rejects_conflicts() {
    let suite = Suite::new("bump-manifest-carried-prerelease");
    let root = suite.scenario("multi");
    let path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: core
                path: core/Cargo.toml
              - name: cli
                path: cli/Cargo.toml
        "},
    );
    root.file(
        "core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "core"
            version = "0.8.0-rc.2"
        "#},
    );
    root.file(
        "cli/Cargo.toml",
        indoc! {r#"
            [package]
            name = "cli"
            version = "0.4.0-rc.1"
        "#},
    );
    let config = Config::load(&path).expect("config");

    let patch_fragment = parse_str(
        indoc! {"
            ---
            core: patch
            ---

            Continue rc.
        "},
        "patch.md",
    )
    .expect("patch");
    let continued = prepare::plan(&config, &[patch_fragment], root.path()).expect("continue");
    assert_eq!(continued.len(), 1);
    assert_eq!(continued[0].to, "0.8.0-rc.3");

    let scoped = Overrides::for_action(
        &config,
        Some(VersionAction::Promote),
        &[" core ".into(), String::new()],
    )
    .expect("scoped");
    let (promoted, _) =
        prepare::plan_with_overrides(&config, &[], root.path(), &scoped).expect("promote");
    assert_eq!(promoted.len(), 1);
    assert_eq!(promoted[0].name, "core");
    assert_eq!(promoted[0].to, "0.8.0");

    let conflict_a = parse_str(
        indoc! {"
            ---
            core: patch-rc
            ---

            A.
        "},
        "a.md",
    )
    .expect("a");
    let conflict_b = parse_str(
        indoc! {"
            ---
            core: promote
            ---

            B.
        "},
        "b.md",
    )
    .expect("b");
    let conflict_err =
        prepare::plan(&config, &[conflict_a, conflict_b], root.path()).expect_err("conflict");
    assert_eq!(
        format!("{conflict_err:#}"),
        "package core: conflicting prerelease intents in a.md and b.md"
    );
}

/// Graduating a package whose config statically pins `prerelease` fails naming
/// the static pin so future pushes do not silently re-enter the train.
#[test]
fn static_prerelease_pin_refuses_promotion() {
    let suite = Suite::new("bump-static-pin-refuses-promote");
    let pinned_root = suite.scenario("pinned");
    let pinned_path = common::write_config(
        &pinned_root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                prerelease: rc
        "},
    );
    pinned_root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.8.0-rc.2"
        "#},
    );
    let pinned_cfg = Config::load(&pinned_path).expect("pinned");
    let promote_all =
        Overrides::for_action(&pinned_cfg, Some(VersionAction::Promote), &[]).expect("promote all");
    let pinned_err =
        prepare::plan_with_overrides(&pinned_cfg, &[], pinned_root.path(), &promote_all)
            .expect_err("pinned");
    assert_eq!(
        format!("{pinned_err:#}"),
        r#"package demo: cannot promote while config sets `prerelease = "rc"`; remove `prerelease` from config first"#
    );

    let stable_root = suite.scenario("stable-none-rc");
    let stable_path = common::write_config(
        &stable_root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    stable_root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.8.0"
        "#},
    );
    let stable_cfg = Config::load(&stable_path).expect("stable");
    let none_rc = parse_str(
        indoc! {"
            ---
            demo: none-rc
            ---

            Switch tag.
        "},
        "none-rc.md",
    )
    .expect("none-rc");
    let none_rc_err =
        prepare::plan(&stable_cfg, &[none_rc], stable_root.path()).expect_err("none-rc on stable");
    assert_eq!(
        format!("{none_rc_err:#}"),
        r#"package demo (0.8.0) is not a prerelease; use a bump such as `patch-rc` or `minor-rc` to enter prerelease "rc""#
    );
}

#[test]
fn promote_error_paths_and_duplicate_promote_fragments() {
    let suite = Suite::new("bump-promote-errors-and-dup");
    let stable_root = suite.scenario("stable");
    let stable_path = common::write_config(
        &stable_root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    stable_root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.8.0"
        "#},
    );
    let stable_cfg = Config::load(&stable_path).expect("stable");

    let pkg_without_action = Overrides::for_action(&stable_cfg, None, &["demo".to_owned()])
        .expect_err("package without action");
    assert_eq!(
        format!("{pkg_without_action:#}"),
        "--package requires --prerelease or --promote"
    );

    let promote_all_stable =
        Overrides::for_action(&stable_cfg, Some(VersionAction::Promote), &[]).expect("promote all");
    let no_pre_err =
        prepare::plan_with_overrides(&stable_cfg, &[], stable_root.path(), &promote_all_stable)
            .expect_err("nothing to promote");
    assert_eq!(
        format!("{no_pre_err:#}"),
        "no package is currently on a prerelease version to promote"
    );

    let promote_named_stable =
        Overrides::for_action(&stable_cfg, Some(VersionAction::Promote), &["demo".into()])
            .expect("promote named");
    let named_err =
        prepare::plan_with_overrides(&stable_cfg, &[], stable_root.path(), &promote_named_stable)
            .expect_err("named stable cannot promote");
    assert_eq!(
        format!("{named_err:#}"),
        "package demo (0.8.0) is not a prerelease, so it cannot promote"
    );

    let rc_root = suite.scenario("dup-promote");
    let rc_path = common::write_config(
        &rc_root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    rc_root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.8.0-rc.2"
        "#},
    );
    let rc_cfg = Config::load(&rc_path).expect("rc");
    let prom_a = parse_str(
        indoc! {"
            ---
            demo: promote
            ---

            Promote A.
        "},
        "prom-a.md",
    )
    .expect("prom-a");
    let prom_b = parse_str(
        indoc! {"
            ---
            demo: promote
            ---

            Promote B.
        "},
        "prom-b.md",
    )
    .expect("prom-b");
    let promoted = prepare::plan(&rc_cfg, &[prom_a, prom_b], rc_root.path()).expect("dup promote");
    assert_eq!(promoted.len(), 1);
    assert_eq!(promoted[0].to, "0.8.0");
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
