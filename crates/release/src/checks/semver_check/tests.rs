mod runner;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use semver::Version;
use verctl_core::fragment::{Bump, Fragment, FragmentMeta, PackageBump};
use verctl_test_support::Suite;

use super::{
    BreakingMark, Decision, checkable, heuristic_features, marked_breaking, pending_bump,
    released_mark, skip_reason,
};

fn version(raw: &str) -> Version {
    Version::parse(raw).unwrap()
}

fn skip(bump: Bump, current: &str, baseline: Option<&str>) -> Option<Decision> {
    skip_marked(bump, BreakingMark::None, current, baseline)
}

fn skip_marked(
    bump: Bump,
    breaking: BreakingMark,
    current: &str,
    baseline: Option<&str>,
) -> Option<Decision> {
    skip_reason(
        "demo",
        bump,
        breaking,
        &version(current),
        baseline.map(version).as_ref(),
    )
    .unwrap()
}

#[test]
fn a_patch_release_is_checked_at_0_0_z_and_0_y_z() {
    assert_eq!(skip(Bump::Patch, "0.0.2", Some("0.0.2")), None);
    assert_eq!(skip(Bump::None, "0.4.10", Some("0.4.10")), None);
    assert_eq!(skip(Bump::Patch, "0.4.11", Some("0.4.10")), None);
}

#[test]
fn a_pending_minor_fragment_skips_the_check() {
    assert_eq!(
        skip(Bump::Minor, "0.0.2", Some("0.0.2")),
        Some(Decision::MinorPending)
    );
}

/// The mark lasts as long as its fragment: once the Version PR consumed
/// it, the next patch is checked again.
#[test]
fn a_patch_bang_fragment_skips_the_check_for_its_release_only() {
    assert_eq!(
        skip_marked(Bump::Patch, BreakingMark::Marked, "0.8.0", Some("0.8.0")),
        Some(Decision::BreakingPatch)
    );
    assert_eq!(
        skip_marked(Bump::Patch, BreakingMark::None, "0.8.1", Some("0.8.1")),
        None
    );
}

/// On the Version PR the fragment is gone, the manifest is one patch above
/// crates.io, and the new section carries the Breaking heading. Once
/// crates.io has that version, the same section does not count.
#[test]
fn the_version_pr_finds_the_mark_in_its_changelog_section() {
    let changelog = indoc! {"
        # Changelog

        ## verctl 0.8.1

        ### Breaking

        - Replace a public field.

        ## verctl 0.8.0

        - Earlier.
    "};
    let v081 = version("0.8.1");
    assert!(released_mark(
        changelog,
        "verctl",
        &v081,
        Some(&version("0.8.0"))
    ));
    assert!(!released_mark(changelog, "verctl", &v081, Some(&v081)));
    assert!(!released_mark(changelog, "verctl", &v081, None));
    let minor = indoc! {"
        ## verctl 0.9.0

        ### Breaking

        - Replace a public field.
    "};
    assert!(!released_mark(
        minor,
        "verctl",
        &version("0.9.0"),
        Some(&version("0.8.0"))
    ));
    assert!(!released_mark(
        changelog,
        "verctl",
        &version("0.8.0"),
        Some(&version("0.7.4"))
    ));
}

/// The baseline is the last stable release, so the Breaking sections of
/// the pre-release train above it are in the compared delta: the mark
/// applies to the train's last release, and ends at the baseline.
#[test]
fn the_mark_of_an_earlier_release_in_the_train_counts() {
    let changelog = verctl_test_support::fixture!("semver_check/prerelease-train.md").text();
    let rc5 = version("0.8.6-rc.5");
    assert!(released_mark(
        &changelog,
        "verctl",
        &rc5,
        Some(&version("0.8.5"))
    ));
    assert!(!released_mark(
        &changelog,
        "verctl",
        &version("0.8.6-rc.1"),
        Some(&version("0.8.5"))
    ));
    let below = indoc! {"
        ## verctl 0.8.6-rc.5

        - Fixed.

        ## verctl 0.8.5

        ### Breaking

        - Released with the baseline.

        ## verctl 0.8.4

        ### Breaking

        - Earlier still.
    "};
    assert!(!released_mark(
        below,
        "verctl",
        &rc5,
        Some(&version("0.8.5"))
    ));
    assert!(!released_mark(
        &changelog,
        "verctl",
        &rc5,
        Some(&version("0.7.9"))
    ));
}

#[test]
fn a_minor_beside_the_mark_keeps_its_own_decision() {
    assert_eq!(
        skip_marked(Bump::Minor, BreakingMark::Marked, "0.8.0", Some("0.8.0")),
        Some(Decision::MinorPending)
    );
}

#[test]
fn the_mark_counts_only_for_the_package_it_names() {
    let fragment = Fragment {
        path: "f.md".into(),
        packages: vec![
            PackageBump {
                name: "demo-core".into(),
                bump: Bump::Patch,
                breaking: true,
                prerelease: None,
            },
            PackageBump {
                name: "demo-cli".into(),
                bump: Bump::Patch,
                breaking: false,
                prerelease: None,
            },
        ],
        summary: String::new(),
        group: None,
        meta: FragmentMeta::default(),
    };
    let fragments = [fragment];
    assert!(marked_breaking(&fragments, "demo-core"));
    assert!(!marked_breaking(&fragments, "demo-cli"));
    assert!(!marked_breaking(&fragments, "other"));
}

#[test]
fn a_version_pr_that_moved_the_minor_skips_the_check() {
    assert_eq!(
        skip(Bump::None, "0.1.0", Some("0.0.2")),
        Some(Decision::VersionMoved)
    );
    assert_eq!(
        skip(Bump::None, "0.5.0", Some("0.4.10")),
        Some(Decision::VersionMoved)
    );
}

#[test]
fn a_crate_with_no_release_is_not_checked() {
    assert_eq!(
        skip(Bump::Patch, "0.0.1", None),
        Some(Decision::Unpublished)
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Checkability {
    Checkable,
    Skipped,
}

#[rstest]
#[case::library("", "src/lib.rs", Checkability::Checkable)]
#[case::binary("", "src/main.rs", Checkability::Skipped)]
#[case::proc_macro(
    indoc! {"
        [lib]
        proc-macro = true
    "},
    "src/lib.rs",
    Checkability::Skipped
)]
#[case::old_proc_macro_spelling(
    indoc! {"
        [lib]
        proc_macro = true
    "},
    "src/lib.rs",
    Checkability::Skipped
)]
fn only_a_library_that_is_not_a_proc_macro_is_checkable(
    #[case] extra: &str,
    #[case] source: &str,
    #[case] expected: Checkability,
) {
    let suite = Suite::new("semver-check-checkable");
    let dir = suite.scenario("case");
    dir.file(source, "");
    let package = indoc! {r#"
        [package]
        name = "demo"
        version = "0.0.2"
    "#};
    let manifest = if extra.is_empty() {
        package.to_owned()
    } else {
        formatdoc! {"
            {package}
            {extra}
        "}
    };
    dir.file("Cargo.toml", &manifest);
    let actual = if checkable(&dir.path().join("Cargo.toml")).unwrap() {
        Checkability::Checkable
    } else {
        Checkability::Skipped
    };
    assert_eq!(actual, expected);
}

#[test]
fn a_crate_at_1_0_fails() {
    let error = skip_reason(
        "demo",
        Bump::Patch,
        BreakingMark::None,
        &version("1.0.0"),
        None,
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("1.0"), "{error:#}");
}

#[test]
fn the_largest_bump_for_the_package_wins() {
    let fragment = |name: &str, bump: Bump| Fragment {
        path: "f.md".into(),
        packages: vec![PackageBump {
            name: name.into(),
            bump,
            breaking: false,
            prerelease: None,
        }],
        summary: String::new(),
        group: None,
        meta: FragmentMeta::default(),
    };
    let fragments = [
        fragment("demo", Bump::Patch),
        fragment("demo", Bump::Minor),
        fragment("other", Bump::Major),
    ];
    assert_eq!(pending_bump(&fragments, "demo"), Bump::Minor);
    assert_eq!(pending_bump(&fragments, "none"), Bump::None);
}

#[test]
fn heuristic_features_matches_cargo_semver_checks_defaults() {
    let selected = heuristic_features([
        "default",
        "input",
        "surface",
        "unstable",
        "unstable-extra",
        "unstable_api",
        "_internal",
        "nightly",
        "bench",
        "no_std",
        "color",
    ]);
    assert_eq!(selected, ["color", "input", "surface"]);
}
