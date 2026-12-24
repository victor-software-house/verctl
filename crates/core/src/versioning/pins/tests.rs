mod tools;
mod whole_lines;

use std::path::PathBuf;

use indoc::indoc;
use rstest::rstest;
use verctl_test_support::{SnapshotScope, Suite};

use super::{Stale, stale, write};
use crate::config::{Occurrences, Pin, PinPattern};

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

const TARBALL: &str = "github:victor-software-house/verctl@{version}";
const INCLUDE: &str = "verctl.git//tasks/ver?ref=v{version}";
const BARE: &str = "verctl@{version}";
const IN_CI: &str = "verctl@{version} in CI";
const IN_PRODUCTION: &str = "verctl@{version} in production";
const TWO_PLACEHOLDERS: &str = "verctl@{version}-{version}";
const FLOATING_SENTENCE: &str = "verctl@{version}.\n";

const ERR_DEFAULT_ARITY_TWO: &str =
    r#"pin <root>/README.md: pattern "verctl@{version}" matches 2 times, expected exactly once"#;
const ERR_DECLARED_MORE_OFTEN: &str = r#"pin <root>/README.md: pattern "github:victor-software-house/verctl@{version}" matches 1 times, expected exactly 2 times"#;
const ERR_BELOW_FLOOR: &str = r#"pin <root>/README.md: pattern "github:victor-software-house/verctl@{version}" matches 1 times, expected 2 or more times"#;
const ERR_MISSING_ONCE: &str = r#"pin <root>/README.md: pattern "verctl@{version} in production" matches 0 times, expected exactly once"#;
const ERR_MISSING_MANY: &str = r#"pin <root>/README.md: pattern "verctl@{version} in production" matches 0 times, expected one or more"#;
const ERR_RETIRED_RETURNED: &str = r#"pin <root>/README.md: pattern "github:victor-software-house/verctl@{version}" matches 1 times, expected never"#;
const ERR_NO_PLACEHOLDER: &str = r#"pin <root>/README.md: pattern "verctl@0.0.1" has no {version}"#;
const ERR_TWO_PLACEHOLDERS: &str =
    r#"pin <root>/README.md: pattern "verctl@{version}-{version}" has more than one {version}"#;
const ERR_FLOATING_UNMATCHED: &str =
    r#"pin <root>/README.md: pattern "verctl@{version}.\n" matches 0 times, expected exactly once"#;

const BARE_UPDATED_TO_1_2_3: &str = indoc! {r#"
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
"#};

/// One before, many pattern sets and versions, each asserted whole.
#[rstest]
#[case::every_declared_spelling_moves_together(
    &[
        (TARBALL, Occurrences::Once),
        (INCLUDE, Occurrences::Once),
        (IN_CI, Occurrences::Once),
    ],
    "0.0.2",
    indoc! {r#"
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
    "#},
)]
#[case::two_digit_part_replaces_whole_number(
    &[(TARBALL, Occurrences::Once)],
    "0.0.10",
    indoc! {r#"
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
    "#},
)]
#[case::release_to_already_served_version_changes_nothing(
    &[(TARBALL, Occurrences::Once), (INCLUDE, Occurrences::Once)],
    "0.0.1",
    BEFORE,
)]
#[case::spelling_declared_twice_moves_twice(
    &[(BARE, Occurrences::Exactly(2))],
    "1.2.3",
    BARE_UPDATED_TO_1_2_3,
)]
#[case::spelling_declared_as_many(
    &[(BARE, Occurrences::Many)],
    "1.2.3",
    BARE_UPDATED_TO_1_2_3,
)]
#[case::two_mentions_clear_floor_of_two(
    &[(BARE, Occurrences::AtLeast(2))],
    "0.0.2",
    indoc! {r#"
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
    "#},
)]
#[case::retired_spelling_stayed_gone(
    &[(IN_PRODUCTION, Occurrences::Never)],
    "0.0.2",
    BEFORE,
)]
fn one_document_pins_every_release_exactly(
    #[case] patterns: &[(&str, Occurrences)],
    #[case] version: &str,
    #[case] after: &str,
) {
    let suite = Suite::new("pins");
    let root = suite.scenario("case");
    let path = root.file(DOC, BEFORE);
    let result = write(
        root.path(),
        &[pattern_pin(DOC, patterns)],
        &versions(version),
    );
    assert_eq!(result.unwrap(), [path][..]);
    assert_eq!(root.read(DOC), after);
}

#[rstest]
#[case::default_arity_with_two_matches(&[(BARE, Occurrences::Once)], "1.2.3", ERR_DEFAULT_ARITY_TWO)]
#[case::declared_more_often_than_present(
    &[(TARBALL, Occurrences::Exactly(2))],
    "0.0.2",
    ERR_DECLARED_MORE_OFTEN,
)]
#[case::one_mention_below_floor_of_two(
    &[(TARBALL, Occurrences::AtLeast(2))],
    "0.0.2",
    ERR_BELOW_FLOOR,
)]
#[case::missing_spelling_once(&[(IN_PRODUCTION, Occurrences::Once)], "0.0.2", ERR_MISSING_ONCE)]
#[case::missing_spelling_many(&[(IN_PRODUCTION, Occurrences::Many)], "0.0.2", ERR_MISSING_MANY)]
#[case::retired_spelling_returned(
    &[(TARBALL, Occurrences::Never)],
    "0.0.2",
    ERR_RETIRED_RETURNED,
)]
#[case::pattern_without_placeholder(
    &[("verctl@0.0.1", Occurrences::Once)],
    "0.0.2",
    ERR_NO_PLACEHOLDER,
)]
#[case::pattern_with_two_placeholders(
    &[(TWO_PLACEHOLDERS, Occurrences::Once)],
    "0.0.2",
    ERR_TWO_PLACEHOLDERS,
)]
#[case::floating_pin_unmatched(
    &[(FLOATING_SENTENCE, Occurrences::Once)],
    "0.0.2",
    ERR_FLOATING_UNMATCHED,
)]
fn one_document_pin_failures_leave_file_untouched(
    #[case] patterns: &[(&str, Occurrences)],
    #[case] version: &str,
    #[case] expected: &str,
) {
    let suite = Suite::new("pins");
    let root = suite.scenario("case");
    root.file(DOC, BEFORE);
    let error = write(
        root.path(),
        &[pattern_pin(DOC, patterns)],
        &versions(version),
    )
    .unwrap_err();
    let root_display = root.path().display().to_string();
    let actual = format!("{error:#}").replace(&root_display, "<root>");
    assert_eq!(actual, expected);
    assert_eq!(root.read(DOC), BEFORE);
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

/// A version verctl never writes, with a `-linux` part or build metadata,
/// matches nothing, so the pin fails before it half-rewrites one.
#[rstest]
#[case::linux_suffix("Get tool-1.2.3-linux-x64 today.\n", "tool-{version}-x64 today")]
#[case::build_metadata("Install verctl@1.0.0+build.5 today.\n", "verctl@{version} today")]
fn a_version_verctl_never_writes_fails_the_pin(#[case] before: &str, #[case] pattern: &str) {
    let suite = Suite::new("pins");
    let root = suite.scenario("non-semver");
    root.file(DOC, before);
    let pins = [pattern_pin(DOC, &[(pattern, Occurrences::Once)])];
    let error = write(root.path(), &pins, &versions("1.3.0")).unwrap_err();
    assert!(
        format!("{error:#}").contains("matches 0 times"),
        "{error:#}"
    );
    assert_eq!(root.read(DOC), before);
}

/// A candidate moves whole to the next version, prerelease included, and
/// a stable one drops the tail.
#[rstest]
#[case::next_prerelease(
    "Install verctl@1.0.0-rc.1 today.\n",
    "1.0.0-rc.2",
    "Install verctl@1.0.0-rc.2 today.\n"
)]
#[case::graduate_to_stable(
    "Install verctl@1.0.0-rc.2 today.\n",
    "1.0.0",
    "Install verctl@1.0.0 today.\n"
)]
fn a_prerelease_pin_moves_whole_to_the_next_version(
    #[case] before: &str,
    #[case] next: &str,
    #[case] after: &str,
) {
    let suite = Suite::new("pins");
    let root = suite.scenario("prerelease");
    root.file(DOC, before);
    let pins = [pattern_pin(
        DOC,
        &[("verctl@{version} today", Occurrences::Once)],
    )];
    write(root.path(), &pins, &versions(next)).unwrap();
    assert_eq!(root.read(DOC), after, "{before}");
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
