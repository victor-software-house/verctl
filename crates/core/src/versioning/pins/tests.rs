mod tools_and_lines;

use indoc::indoc;
use verctl_test_support::{SnapshotScope, Suite};

use super::*;
use crate::config::Occurrences;

const VERCTL: &str = "github:victor-software-house/verctl";

const DOC: &str = "README.md";

/// One hand-authored file with every version spelling a repo really
/// carries:
///
/// - a tagged include
/// - a tarball invocation
/// - a bare mention
/// - a sibling repo's pin that is not ours
/// - a non-version that must not match
const BEFORE: &str = indoc! {r#"
    # verctl

    ```toml
    [task_config]
    includes = [
      "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.0.1",
    ]
    ```

    Install: mise x github:victor-software-house/verctl@0.0.1 -- verctl --version
    Pin verctl@0.0.1 in CI.
    Unrelated: qctl@0.0.1 and forkctl 0.0.19 stay put.
    Floating: verctl@latest.
"#};

/// What a release does to `BEFORE`: the exact bytes, or a failure captured in
/// the snapshot below.
enum Outcome {
    Serves(&'static str),
    Fails,
}

fn versions(to: &str) -> Vec<(String, String)> {
    vec![("verctl".into(), to.into())]
}

/// A pin on this repo's own tool entry in `file`.
fn tool_pin(file: &str, package: &str) -> Pin {
    Pin {
        file: PathBuf::from(file),
        tool: Some(VERCTL.into()),
        pattern_ids: Vec::new(),
        patterns: Vec::new(),
        package: package.into(),
    }
}

/// A pin that knows nothing about `file` but the text around the version.
fn pattern_pin(file: &str, patterns: &[(&str, Occurrences)]) -> Pin {
    Pin {
        file: PathBuf::from(file),
        tool: None,
        pattern_ids: Vec::new(),
        patterns: patterns
            .iter()
            .map(|(text, occurrences)| PinPattern {
                r#match: (*text).to_owned(),
                occurrences: *occurrences,
                whole_line: false,
            })
            .collect(),
        package: "verctl".into(),
    }
}

/// `check` lists each pin left behind: one that names another version,
/// and one whose pattern does not match at its declared count.
#[test]
fn stale_names_each_pin_left_behind() {
    let suite = Suite::new("pins");
    let root = suite.scenario("stale");
    root.file(DOC, BEFORE);
    let current = [
        pattern_pin(DOC, &[("verctl@{version} in CI", Occurrences::Once)]),
        pattern_pin(DOC, &[("Floating: verctl@{version}.", Occurrences::Once)]),
    ];
    assert_eq!(
        stale(root.path(), &current[..1], &versions("0.0.1")),
        Vec::<Stale>::new()
    );
    let found = stale(root.path(), &current, &versions("0.0.2"));
    let summary: Vec<String> = found
        .iter()
        .map(|pin| format!("{}: {}", pin.file.display(), pin.problem))
        .collect();
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(summary.join("\n"), @r#"
    README.md: names a version other than verctl 0.0.2
    README.md: pin <root>/README.md: pattern "Floating: verctl@{version}." matches 0 times, expected exactly once
    "#);
    assert_eq!(root.read(DOC), BEFORE);
}

/// One before, many pattern sets and versions, each asserted whole.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one case per scenario; a table, not logic"
)]
fn one_document_pins_every_release_exactly() {
    let tarball = "github:victor-software-house/verctl@{version}";
    let include = "verctl.git//tasks/ver?ref=v{version}";
    let bare = "verctl@{version}";
    let cases = [
        (
            "every declared spelling moves together",
            &[
                (tarball, Occurrences::Once),
                (include, Occurrences::Once),
                ("verctl@{version} in CI", Occurrences::Once),
            ][..],
            "0.0.2",
            Outcome::Serves(indoc! {r#"
                # verctl

                ```toml
                [task_config]
                includes = [
                  "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.0.2",
                ]
                ```

                Install: mise x github:victor-software-house/verctl@0.0.2 -- verctl --version
                Pin verctl@0.0.2 in CI.
                Unrelated: qctl@0.0.1 and forkctl 0.0.19 stay put.
                Floating: verctl@latest.
            "#}),
        ),
        (
            "a version with a two-digit part replaces the whole number",
            &[(tarball, Occurrences::Once)][..],
            "0.0.10",
            Outcome::Serves(indoc! {r#"
                # verctl

                ```toml
                [task_config]
                includes = [
                  "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.0.1",
                ]
                ```

                Install: mise x github:victor-software-house/verctl@0.0.10 -- verctl --version
                Pin verctl@0.0.1 in CI.
                Unrelated: qctl@0.0.1 and forkctl 0.0.19 stay put.
                Floating: verctl@latest.
            "#}),
        ),
        (
            "a release to the version already served changes nothing",
            &[(tarball, Occurrences::Once), (include, Occurrences::Once)][..],
            "0.0.1",
            Outcome::Serves(BEFORE),
        ),
        (
            "a spelling the file says twice, declared twice, moves twice",
            &[(bare, Occurrences::Exactly(2))][..],
            "1.2.3",
            Outcome::Serves(indoc! {r#"
                # verctl

                ```toml
                [task_config]
                includes = [
                  "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.0.1",
                ]
                ```

                Install: mise x github:victor-software-house/verctl@1.2.3 -- verctl --version
                Pin verctl@1.2.3 in CI.
                Unrelated: qctl@0.0.1 and forkctl 0.0.19 stay put.
                Floating: verctl@latest.
            "#}),
        ),
        (
            "a spelling whose mentions come and go, declared as many",
            &[(bare, Occurrences::Many)][..],
            "1.2.3",
            Outcome::Serves(indoc! {r#"
                # verctl

                ```toml
                [task_config]
                includes = [
                  "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.0.1",
                ]
                ```

                Install: mise x github:victor-software-house/verctl@1.2.3 -- verctl --version
                Pin verctl@1.2.3 in CI.
                Unrelated: qctl@0.0.1 and forkctl 0.0.19 stay put.
                Floating: verctl@latest.
            "#}),
        ),
        (
            "two mentions clear a floor of two",
            &[(bare, Occurrences::AtLeast(2))][..],
            "0.0.2",
            Outcome::Serves(indoc! {r#"
                # verctl

                ```toml
                [task_config]
                includes = [
                  "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.0.1",
                ]
                ```

                Install: mise x github:victor-software-house/verctl@0.0.2 -- verctl --version
                Pin verctl@0.0.2 in CI.
                Unrelated: qctl@0.0.1 and forkctl 0.0.19 stay put.
                Floating: verctl@latest.
            "#}),
        ),
        (
            "the same spelling left at the default arity fails",
            &[(bare, Occurrences::Once)][..],
            "1.2.3",
            Outcome::Fails,
        ),
        (
            "a spelling declared more often than the file says it fails",
            &[(tarball, Occurrences::Exactly(2))][..],
            "0.0.2",
            Outcome::Fails,
        ),
        (
            "one mention does not clear a floor of two",
            &[(tarball, Occurrences::AtLeast(2))][..],
            "0.0.2",
            Outcome::Fails,
        ),
        (
            "a spelling the file lost fails",
            &[("verctl@{version} in production", Occurrences::Once)][..],
            "0.0.2",
            Outcome::Fails,
        ),
        (
            "a spelling declared as many, with none left, fails",
            &[("verctl@{version} in production", Occurrences::Many)][..],
            "0.0.2",
            Outcome::Fails,
        ),
        (
            "a retired spelling that came back fails",
            &[(tarball, Occurrences::Never)][..],
            "0.0.2",
            Outcome::Fails,
        ),
        (
            "a retired spelling that stayed gone is satisfied",
            &[("verctl@{version} in production", Occurrences::Never)][..],
            "0.0.2",
            Outcome::Serves(BEFORE),
        ),
        (
            "a pattern with no placeholder fails",
            &[("verctl@0.0.1", Occurrences::Once)][..],
            "0.0.2",
            Outcome::Fails,
        ),
        (
            "a pattern with two placeholders fails",
            &[("verctl@{version}-{version}", Occurrences::Once)][..],
            "0.0.2",
            Outcome::Fails,
        ),
        (
            "a floating pin is not a version and cannot be tracked",
            &[("verctl@{version}.\n", Occurrences::Once)][..],
            "0.0.2",
            Outcome::Fails,
        ),
    ];
    let suite = Suite::new("pins");
    let mut failures = Vec::new();
    let mut scope = SnapshotScope::new().omit_expression();
    for (index, (label, patterns, version, outcome)) in cases.into_iter().enumerate() {
        let root = suite.scenario(&format!("case-{index}"));
        let path = root.file(DOC, BEFORE);
        let result = write(
            root.path(),
            &[pattern_pin(DOC, patterns)],
            &versions(version),
        );
        match outcome {
            Outcome::Serves(after) => {
                assert_eq!(result.unwrap(), [path][..], "{label}");
                assert_eq!(root.read(DOC), after, "{label}");
            }
            Outcome::Fails => {
                scope = scope.path(root.path(), "<root>");
                failures.push(format!("{label}: {:#}", result.unwrap_err()));
                assert_eq!(root.read(DOC), BEFORE, "{label}");
            }
        }
    }
    let _guard = scope.bind_to_scope();
    insta::assert_snapshot!(failures.join("\n"), @r#"
    the same spelling left at the default arity fails: pin <root>/README.md: pattern "verctl@{version}" matches 2 times, expected exactly once
    a spelling declared more often than the file says it fails: pin <root>/README.md: pattern "github:victor-software-house/verctl@{version}" matches 1 times, expected exactly 2 times
    one mention does not clear a floor of two: pin <root>/README.md: pattern "github:victor-software-house/verctl@{version}" matches 1 times, expected 2 or more times
    a spelling the file lost fails: pin <root>/README.md: pattern "verctl@{version} in production" matches 0 times, expected exactly once
    a spelling declared as many, with none left, fails: pin <root>/README.md: pattern "verctl@{version} in production" matches 0 times, expected one or more
    a retired spelling that came back fails: pin <root>/README.md: pattern "github:victor-software-house/verctl@{version}" matches 1 times, expected never
    a pattern with no placeholder fails: pin <root>/README.md: pattern "verctl@0.0.1" has no {version}
    a pattern with two placeholders fails: pin <root>/README.md: pattern "verctl@{version}-{version}" has more than one {version}
    a floating pin is not a version and cannot be tracked: pin <root>/README.md: pattern "verctl@{version}.\n" matches 0 times, expected exactly once
    "#);
}

/// A version verctl never writes, with a `-linux` part or build metadata,
/// matches nothing, so the pin fails before it half-rewrites one.
#[test]
fn a_version_verctl_never_writes_fails_the_pin() {
    let suite = Suite::new("pins");
    for (index, (before, pattern)) in [
        (
            "Get tool-1.2.3-linux-x64 today.\n",
            "tool-{version}-x64 today",
        ),
        (
            "Install verctl@1.0.0+build.5 today.\n",
            "verctl@{version} today",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let root = suite.scenario(&format!("non-semver-{index}"));
        root.file(DOC, before);
        let pins = [pattern_pin(DOC, &[(pattern, Occurrences::Once)])];
        let error = write(root.path(), &pins, &versions("1.3.0")).unwrap_err();
        assert!(
            format!("{error:#}").contains("matches 0 times"),
            "{error:#}"
        );
        assert_eq!(root.read(DOC), before);
    }
}

/// A candidate moves whole to the next version, prerelease included, and
/// a stable one drops the tail.
#[test]
fn a_prerelease_pin_moves_whole_to_the_next_version() {
    let suite = Suite::new("pins");
    for (index, (before, next, after)) in [
        (
            "Install verctl@1.0.0-rc.1 today.\n",
            "1.0.0-rc.2",
            "Install verctl@1.0.0-rc.2 today.\n",
        ),
        (
            "Install verctl@1.0.0-rc.2 today.\n",
            "1.0.0",
            "Install verctl@1.0.0 today.\n",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let root = suite.scenario(&format!("prerelease-{index}"));
        root.file(DOC, before);
        let pins = [pattern_pin(
            DOC,
            &[("verctl@{version} today", Occurrences::Once)],
        )];
        write(root.path(), &pins, &versions(next)).unwrap();
        assert_eq!(root.read(DOC), after, "{before}");
    }
}

/// Two pins in the same file, back to back, with nothing between them.
#[test]
fn adjacent_matches_both_move() {
    let suite = Suite::new("pins");
    let root = suite.scenario("adjacent");
    root.file(DOC, "verctl@0.0.1verctl@0.0.1\n");
    let pins = [pattern_pin(
        DOC,
        &[("verctl@{version}", Occurrences::Exactly(2))],
    )];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(root.read(DOC), "verctl@0.0.2verctl@0.0.2\n");
}

/// `$1` is a valid capture reference, so an expanding replacement would
/// swallow it. A served task file passes `"$1"` right beside its pin.
#[test]
fn a_dollar_sign_in_the_pattern_stays_a_dollar_sign() {
    let suite = Suite::new("pins");
    let root = suite.scenario("dollar-sign");
    let before = "exec verctl@0.0.1 \"$1\"\n";
    root.file("tasks/ver/ver", before);
    let pins = [pattern_pin(
        "tasks/ver/ver",
        &[(r#"verctl@{version} "$1""#, Occurrences::Once)],
    )];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(root.read("tasks/ver/ver"), "exec verctl@0.0.2 \"$1\"\n");
}

/// The text around the version is literal: `.`, `?`, and `//` mean
/// themselves, so a line spelled with other characters is not a match.
#[test]
fn the_text_around_the_version_is_literal_not_a_regex() {
    let suite = Suite::new("pins");
    let root = suite.scenario("literal");
    let before = indoc! {"
        verctl.git//tasks/ver?ref=v0.0.1
        verctlxgitZZtasksZverYrefZv0.0.1
    "};
    root.file(DOC, before);
    let pins = [pattern_pin(
        DOC,
        &[("verctl.git//tasks/ver?ref=v{version}", Occurrences::Once)],
    )];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read(DOC),
        indoc! {"
            verctl.git//tasks/ver?ref=v0.0.2
            verctlxgitZZtasksZverYrefZv0.0.1
        "}
    );
}

/// A file that parses as nothing: the served task is a bash script.
#[test]
fn rewrites_a_pin_in_a_file_that_is_not_toml() {
    let suite = Suite::new("pins");
    let root = suite.scenario("non-toml");
    let before = indoc! {r#"
        #!/usr/bin/env bash
        #MISE tools = { "github:victor-software-house/verctl" = "0.0.1" }

        exec verctl "$@"
    "#};
    root.file("tasks/ver/ver", before);
    let pins = [pattern_pin(
        "tasks/ver/ver",
        &[(
            r#""github:victor-software-house/verctl" = "{version}""#,
            Occurrences::Once,
        )],
    )];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read("tasks/ver/ver"),
        indoc! {r#"
            #!/usr/bin/env bash
            #MISE tools = { "github:victor-software-house/verctl" = "0.0.2" }

            exec verctl "$@"
        "#}
    );
}

#[test]
fn a_pattern_pin_on_a_package_no_fragment_bumped_stays_put() {
    let suite = Suite::new("pins");
    let root = suite.scenario("unbumped-pattern");
    root.file(DOC, BEFORE);
    let mut pin = pattern_pin(DOC, &[("verctl@{version} in CI", Occurrences::Once)]);
    pin.package = "other".into();
    assert_eq!(
        write(root.path(), &[pin], &versions("0.0.2")).unwrap(),
        Vec::<PathBuf>::new()
    );
    assert_eq!(root.read(DOC), BEFORE);
}

#[test]
fn a_dry_run_reports_the_file_without_writing_it() {
    let suite = Suite::new("pins");
    let root = suite.scenario("dry-run");
    let path = root.file(DOC, BEFORE);
    let pins = [pattern_pin(
        DOC,
        &[("verctl@{version} in CI", Occurrences::Once)],
    )];
    assert_eq!(
        plan(root.path(), &pins, &versions("0.0.2")).unwrap(),
        [path][..]
    );
    assert_eq!(root.read(DOC), BEFORE);
}
