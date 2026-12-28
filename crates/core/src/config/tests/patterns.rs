use anyhow::Result;
use indoc::formatdoc;
use rstest::rstest;

use super::{PACKAGE, load};
use crate::config::{ARITY, Config};

/// Every arity a repo can write, in the spelling it writes it.
#[test]
fn every_occurrence_form_parses_and_means_what_it_says() {
    let config = load(&verctl_test_support::fixture!("config/occurrences.yaml").text()).unwrap();
    let allowed: Vec<Vec<usize>> = config.pins[0]
        .patterns
        .iter()
        .map(|pattern| (0..4).filter(|n| pattern.occurrences.allows(*n)).collect())
        .collect();
    assert_eq!(
        allowed,
        [
            vec![1],       // omitted: exactly once
            vec![1],       // once
            vec![1, 2, 3], // many
            vec![0],       // never
            vec![2],       // exactly 2
            vec![2, 3],    // at least 2
        ]
    );
}

/// A section verctl does not know is a typo. A typo that loads is a
/// release that does none of what the section was meant to do.
#[test]
fn a_misspelled_section_stops_the_load() {
    let error = load(&formatdoc! {r#"
        {PACKAGE}
        pattern:
          install:
            match: "demo@{{version}} --"
    "#})
    .expect_err("pattern is not a section");
    assert!(format!("{error:#}").contains("pattern"), "{error:#}");
}

/// A bound is one key and its number. A second key means the arity was
/// mistyped, and falling through to whichever variant the first key
/// satisfies would pin a count nobody wrote.
#[test]
fn a_bound_with_a_second_key_is_not_the_bound_it_starts_with() {
    let error = load(&formatdoc! {r#"
        {PACKAGE}
        patterns:
          wrong:
            match: "a@{{version}} --"
            occurrences: {{exactly: 2, at_leats: 3}}

        pins:
          - file: README.md
            package: demo
            patterns: [wrong]
    "#})
    .expect_err("at_leats is not a key");
    assert!(format!("{error:#}").contains(ARITY), "{error:#}");
}

/// A count that is not a whole number is the same mistake as a wrong
/// key. It is reported in the same words instead of serde's.
#[rstest]
#[case::negative("-1")]
#[case::word("many")]
fn a_bound_with_a_bad_count_names_the_arity(#[case] count: &str) {
    let error = load(&formatdoc! {r#"
        {PACKAGE}
        patterns:
          wrong:
            match: "a@{{version}} --"
            occurrences: {{exactly: {count}}}

        pins:
          - file: README.md
            package: demo
            patterns: [wrong]
    "#})
    .expect_err("the count is not a whole number");
    assert!(format!("{error:#}").contains(ARITY), "{count}: {error:#}");
}

#[test]
fn an_unknown_arity_is_not_silently_a_default() {
    let broken = load(&formatdoc! {r#"
        {PACKAGE}
        patterns:
          wrong:
            match: "a@{{version}} --"
            occurrences: sometimes

        pins:
          - file: README.md
            package: demo
            patterns: [wrong]
    "#});
    let error = broken.expect_err("unknown occurrences");
    insta::assert_snapshot!(
        format!("{error:#}"),
        @".config/ver.yaml:8:18: must be once, many, never, {exactly: N}, or {at_least: N}"
    );
}

/// One spelling, named once, carried by two files: what ids are for.
#[test]
fn one_named_pattern_serves_every_file_that_lists_it() {
    let config = load(&formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@{{version}} --"
          mention:
            match: "v{{version}} --"
            occurrences: many

        pins:
          - file: README.md
            package: demo
            patterns: [install, mention]
          - file: docs/install.md
            package: demo
            patterns: [install]
    "#})
    .unwrap();
    let carried: Vec<Vec<&str>> = config
        .pins
        .iter()
        .map(|pin| {
            pin.patterns
                .iter()
                .map(|pattern| pattern.r#match.as_str())
                .collect()
        })
        .collect();
    assert_eq!(
        carried,
        [
            vec!["demo@{version} --", "v{version} --"],
            vec!["demo@{version} --"]
        ],
        "each file carries the patterns it lists, in the order it lists them"
    );
}

#[derive(Debug, Clone, Copy)]
enum MatchScope {
    Inline,
    WholeLine,
}

impl MatchScope {
    const fn whole_line_yaml(self) -> &'static str {
        match self {
            Self::Inline => "false",
            Self::WholeLine => "true",
        }
    }
}

fn load_skill_pattern(text: &str, scope: MatchScope) -> Result<Config> {
    let whole_line = scope.whole_line_yaml();
    load(&formatdoc! {"
        {PACKAGE}
        patterns:
          skill:
            match: '{text}'
            whole_line: {whole_line}

        pins:
          - file: README.md
            package: demo
            patterns: [skill]
    "})
}

/// Each side of `{version}` needs text a version cannot contain, or the
/// line under `whole_line`.
#[rstest]
#[case::tar_gz("name-{version}.tar.gz", MatchScope::Inline)]
#[case::download_linux("download/v{version}-linux", MatchScope::Inline)]
#[case::v_tar("v{version}.tar", MatchScope::Inline)]
#[case::space_dash("demo@{version} --", MatchScope::Inline)]
#[case::backticks("`demo@{version}`", MatchScope::Inline)]
#[case::dash_digit_word("v{version}-1x", MatchScope::Inline)]
#[case::whole_line_prefix("verctl-{version}", MatchScope::WholeLine)]
#[case::whole_line_yaml_key("version: {version}", MatchScope::WholeLine)]
#[case::whole_line_bare("{version}", MatchScope::WholeLine)]
fn a_well_bounded_pattern_loads(#[case] text: &str, #[case] scope: MatchScope) {
    load_skill_pattern(text, scope).expect(text);
}

/// Each side of `{version}` needs text a version cannot contain, or the
/// line under `whole_line`. Every refusal names the pattern and the side.
#[rstest]
#[case::bare_inline("{version}", MatchScope::Inline, "nothing before {version}")]
#[case::missing_after_dash("verctl-{version}", MatchScope::Inline, "nothing after {version}")]
#[case::missing_after_key(
    "version: {version}",
    MatchScope::Inline,
    "skill: nothing after {version}"
)]
#[case::dot_after(
    "verctl@{version}.",
    MatchScope::Inline,
    r#""." after {version} contains only digits, '.', '-', and '+'"#
)]
#[case::dash_after(
    "v{version}-",
    MatchScope::Inline,
    r#""-" after {version} contains only digits, '.', '-', and '+'"#
)]
#[case::plus_after(
    "v{version}+",
    MatchScope::Inline,
    r#""+" after {version} contains only digits, '.', '-', and '+'"#
)]
#[case::dash_before(
    "-{version}",
    MatchScope::Inline,
    r#""-" before {version} contains only digits, '.', '-', and '+'"#
)]
#[case::missing_before_dot_digit("{version}.1", MatchScope::Inline, "nothing before {version}")]
#[case::whole_line_dot_digit_after(
    "{version}.1",
    MatchScope::WholeLine,
    r#"".1" after {version} contains only digits, '.', '-', and '+'"#
)]
#[case::whole_line_dash_after(
    "version: {version}-",
    MatchScope::WholeLine,
    r#""-" after {version} contains only digits, '.', '-', and '+'"#
)]
fn an_unbounded_pattern_fails_naming_the_side(
    #[case] text: &str,
    #[case] scope: MatchScope,
    #[case] needle: &str,
) {
    let error = load_skill_pattern(text, scope).expect_err(text);
    let report = format!("{error:#}");
    assert!(report.contains(needle), "{text}: {report}");
}

/// A digit, or a `.` and a digit, next to `{version}` lets a longer version
/// match in part, whatever the rest of the literal contains.
#[rstest]
#[case::dot_digit_after(
    "v{version}.5x",
    MatchScope::Inline,
    r#"".5x" after {version} puts a digit, or a '.' and a digit, next to the version"#
)]
#[case::digit_after(
    "v{version}1x",
    MatchScope::Inline,
    r#""1x" after {version} puts a digit, or a '.' and a digit, next to the version"#
)]
#[case::digit_dot_before(
    "x1.{version}-linux",
    MatchScope::Inline,
    r#""x1." before {version} puts a digit, or a '.' and a digit, next to the version"#
)]
#[case::digit_before(
    "x1{version}-linux",
    MatchScope::Inline,
    r#""x1" before {version} puts a digit, or a '.' and a digit, next to the version"#
)]
#[case::whole_line_dot_digit_after(
    "{version}.1x",
    MatchScope::WholeLine,
    r#"".1x" after {version} puts a digit, or a '.' and a digit, next to the version"#
)]
fn a_digit_next_to_the_version_leaves_the_side_open(
    #[case] text: &str,
    #[case] scope: MatchScope,
    #[case] needle: &str,
) {
    let error = load_skill_pattern(text, scope).expect_err(text);
    let report = format!("{error:#}");
    assert!(report.contains(needle), "{text}: {report}");
}

#[rstest]
#[case::undeclared_pattern_id(
    formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@{{version}} --"

        pins:
          - file: README.md
            package: demo
            patterns: [install, instal]
    "#},
    "pins[0].pattern_ids: no patterns.instal",
)]
#[case::duplicate_pattern_id(
    formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@{{version}} --"

        pins:
          - file: README.md
            package: demo
            patterns: [install, install]
    "#},
    r#"pins[0].pattern_ids: lists "install" twice"#,
)]
#[case::unused_pattern(
    formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@{{version}} --"
          orphan:
            match: "old@{{version}} --"

        pins:
          - file: README.md
            package: demo
            patterns: [install]
    "#},
    r#"patterns: "orphan" is declared and no pin lists it"#,
)]
#[case::pin_without_tool_or_pattern(
    formatdoc! {"
        {PACKAGE}
        pins:
          - file: README.md
            package: demo
    "},
    "pins[0].pattern_ids: needs a tool or a pattern to rewrite",
)]
#[case::pattern_missing_version_placeholder(
    formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@1.2.3"

        pins:
          - file: README.md
            package: demo
            patterns: [install]
    "#},
    "patterns: install: match says {version} 0 times",
)]
#[case::pin_outside_repo(
    formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@{{version}} --"

        pins:
          - file: ../elsewhere/README.md
            package: demo
            patterns: [install]
    "#},
    "pins[0].file: must stay inside the repository",
)]
#[case::pin_unknown_package(
    formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@{{version}} --"

        pins:
          - file: README.md
            package: ghost
            patterns: [install]
    "#},
    r#"pins[0].package: "ghost" is not a declared package"#,
)]
#[case::runner_empty_labels(
    formatdoc! {"
        {PACKAGE}
        runners:
          ghost:
            labels: []
    "},
    "runners.ghost.labels: must declare at least one label",
)]
#[case::empty_template_suffix(
    formatdoc! {r#"
        {PACKAGE}
        templates:
          suffix: ""
    "#},
    "templates.suffix: cannot be empty — it is what marks a file",
)]
#[case::tag_unknown_placeholder(
    formatdoc! {r#"
        {PACKAGE}
        tags:
          template: "v{{ver}}"
    "#},
    "tags.template: names {ver}, and the only placeholders are {version} and {name}",
)]
#[case::tag_no_placeholder(
    formatdoc! {r#"
        {PACKAGE}
        tags:
          template: "latest"
    "#},
    "tags.template: has no placeholder",
)]
#[case::tag_only_name_placeholder(
    formatdoc! {r#"
        {PACKAGE}
        tags:
          template: "{{name}}"
    "#},
    "tags.template: must say {version}",
)]
#[case::tag_empty_template(
    formatdoc! {r#"
        {PACKAGE}
        tags:
          template: ""
    "#},
    "tags.template: cannot be empty",
)]
#[case::tag_leftover_brace(
    formatdoc! {r#"
        {PACKAGE}
        tags:
          template: "v{{version}}}}"
    "#},
    "tags.template: has a '{' or '}' that is not {version} or {name}",
)]
fn a_config_that_breaks_a_rule_stops_the_load(#[case] body: String, #[case] expected: &str) {
    let error = load(&body).expect_err(expected);
    assert!(format!("{error:#}").contains(expected), "{error:#}");
}
