use indoc::formatdoc;

use super::super::ARITY;
use super::{PACKAGE, load};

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
#[test]
fn a_bound_with_a_bad_count_names_the_arity() {
    for count in ["-1", "many"] {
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

/// Each side of `{version}` needs text a version cannot contain, or the
/// line under `whole_line`. Every refusal names the pattern and the side.
#[test]
fn a_pattern_marks_where_the_version_starts_and_ends() {
    let only = "contains only digits, '.', '-', and '+'";
    let cases = [
        ("name-{version}.tar.gz", false, None),
        ("download/v{version}-linux", false, None),
        ("v{version}.tar", false, None),
        ("demo@{version} --", false, None),
        ("`demo@{version}`", false, None),
        ("verctl-{version}", true, None),
        ("version: {version}", true, None),
        ("{version}", true, None),
        (
            "{version}",
            false,
            Some("nothing before {version}".to_owned()),
        ),
        (
            "verctl-{version}",
            false,
            Some("nothing after {version}".to_owned()),
        ),
        (
            "version: {version}",
            false,
            Some("skill: nothing after {version}".to_owned()),
        ),
        (
            "verctl@{version}.",
            false,
            Some(format!(r#""." after {{version}} {only}"#)),
        ),
        (
            "v{version}-",
            false,
            Some(format!(r#""-" after {{version}} {only}"#)),
        ),
        (
            "v{version}+",
            false,
            Some(format!(r#""+" after {{version}} {only}"#)),
        ),
        (
            "-{version}",
            false,
            Some(format!(r#""-" before {{version}} {only}"#)),
        ),
        (
            "{version}.1",
            false,
            Some("nothing before {version}".to_owned()),
        ),
        (
            "{version}.1",
            true,
            Some(format!(r#"".1" after {{version}} {only}"#)),
        ),
        (
            "version: {version}-",
            true,
            Some(format!(r#""-" after {{version}} {only}"#)),
        ),
    ];
    assert_bounds(cases);
}

/// A digit, or a `.` and a digit, next to `{version}` lets a longer version
/// match in part, whatever the rest of the literal contains.
#[test]
fn a_digit_next_to_the_version_leaves_the_side_open() {
    let near = "puts a digit, or a '.' and a digit, next to the version";
    assert_bounds([
        ("v{version}.tar", false, None),
        ("v{version}-1x", false, None),
        (
            "v{version}.5x",
            false,
            Some(format!(r#"".5x" after {{version}} {near}"#)),
        ),
        (
            "v{version}1x",
            false,
            Some(format!(r#""1x" after {{version}} {near}"#)),
        ),
        (
            "x1.{version}-linux",
            false,
            Some(format!(r#""x1." before {{version}} {near}"#)),
        ),
        (
            "x1{version}-linux",
            false,
            Some(format!(r#""x1" before {{version}} {near}"#)),
        ),
        (
            "{version}.1x",
            true,
            Some(format!(r#"".1x" after {{version}} {near}"#)),
        ),
    ]);
}

/// Loads one `skill` pattern per case and checks that it loads, or that
/// the refusal names the needle.
fn assert_bounds<const N: usize>(cases: [(&str, bool, Option<String>); N]) {
    for (text, whole_line, refusal) in cases {
        let loaded = load(&formatdoc! {"
            {PACKAGE}
            patterns:
              skill:
                match: '{text}'
                whole_line: {whole_line}

            pins:
              - file: README.md
                package: demo
                patterns: [skill]
        "});
        match (loaded, refusal) {
            (Ok(_), None) => {}
            (Err(error), Some(needle)) => {
                let report = format!("{error:#}");
                assert!(report.contains(needle.as_str()), "{text}: {report}");
            }
            (outcome, _) => panic!("{text} (whole_line: {whole_line}): {outcome:?}"),
        }
    }
}
fn a_config_that_breaks_a_rule_stops_the_load() {
    let cases = [
        (
            "an id no patterns section declares",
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
        ),
        (
            "the same id listed twice",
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
        ),
        (
            "a pattern no pin lists",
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
        ),
        (
            "a pin with nothing to rewrite",
            formatdoc! {"
                {PACKAGE}
                pins:
                  - file: README.md
                    package: demo
            "},
            "pins[0].pattern_ids: needs a tool or a pattern to rewrite",
        ),
        (
            "a spelling with nowhere to put the version",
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
        ),
        (
            "a pin reaching out of the repository",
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
        ),
        (
            "a pin naming an undeclared package",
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
        ),
        (
            "a machine no label can find",
            formatdoc! {"
                {PACKAGE}
                runners:
                  ghost:
                    labels: []
            "},
            "runners.ghost.labels: must declare at least one label",
        ),
        (
            "a suffix that makes every file a template",
            formatdoc! {r#"
                {PACKAGE}
                templates:
                  suffix: ""
            "#},
            "templates.suffix: cannot be empty — it is what marks a file",
        ),
        (
            "a tag template naming a placeholder that does not exist",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "v{{ver}}"
            "#},
            "tags.template: names {ver}, and the only placeholders are {version} and {name}",
        ),
        (
            "a tag template with no placeholder",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "latest"
            "#},
            "tags.template: has no placeholder",
        ),
        (
            "a tag template with only the package name",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "{{name}}"
            "#},
            "tags.template: must say {version}",
        ),
        (
            "an empty tag template",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: ""
            "#},
            "tags.template: cannot be empty",
        ),
        (
            "a tag template with a leftover brace",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "v{{version}}}}"
            "#},
            "tags.template: has a '{' or '}' that is not {version} or {name}",
        ),
    ];
    for (scenario, body, expected) in cases {
        let error = load(&body).expect_err(scenario);
        assert!(
            format!("{error:#}").contains(expected),
            "{scenario}: {error:#}"
        );
    }
}
