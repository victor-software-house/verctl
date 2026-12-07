use indoc::indoc;
use verctl::bump::current_prerelease;
use verctl::config::{Config, Prerelease};
use verctl::fragment::{Bump, PrereleaseIntent, parse_str};
use verctl::prepare;
use verctl::prepare::{Overrides, VersionAction};

use crate::common;
use crate::common::Suite;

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
