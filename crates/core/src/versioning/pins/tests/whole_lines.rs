use std::{
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use indoc::indoc;
use rstest::rstest;
use verctl_test_support::Suite;

use super::{BEFORE, DOC, VERCTL, pattern_pin, versions};
use crate::{
    config::{Occurrences, Pin, PinPattern},
    pins::{ensure_inside, plan, write},
};

fn skill_whole_line_pin() -> Pin {
    Pin {
        file: PathBuf::from("SKILL.md"),
        tool: None,
        pattern_ids: Vec::new(),
        patterns: vec![PinPattern {
            r#match: "version: {version}".into(),
            occurrences: Occurrences::Once,
            whole_line: true,
        }],
        package: "verctl".into(),
    }
}

/// A line-owning spelling anchors on the line and ignores the text next to
/// it. Every case here is the same pattern against a different document.
/// Only the neighbourhood changes.
#[rstest]
#[case::sibling_key_untouched(
    indoc! {"
        ---
        name: demo
        version: 0.0.1
        files: [a.md]
        ---
    "},
    indoc! {"
        ---
        name: demo
        version: 0.0.2
        files: [a.md]
        ---
    "},
)]
#[case::words_inside_sentence_ignored(
    indoc! {"
        ---
        version: 0.0.1
        ---

        Write version: 9.9.9 when you mean the tool's own.
    "},
    indoc! {"
        ---
        version: 0.0.2
        ---

        Write version: 9.9.9 when you mean the tool's own.
    "},
)]
#[case::crlf_line_endings_preserved(
    "---\r\nversion: 0.0.1\r\n---\r\n",
    "---\r\nversion: 0.0.2\r\n---\r\n"
)]
fn a_whole_line_pattern_owns_its_line_and_nothing_else(#[case] before: &str, #[case] after: &str) {
    let suite = Suite::new("pins");
    let root = suite.scenario("whole-line");
    root.file("SKILL.md", before);
    write(root.path(), &[skill_whole_line_pin()], &versions("0.0.2")).unwrap();
    assert_eq!(root.read("SKILL.md"), after);
}

#[rstest]
#[case::trailing_suffix(
    indoc! {"
        ---
        version: 0.0.1_local
        ---
    "},
    "matches 0 times",
)]
#[case::indented_key(
    indoc! {"
        ---
        tool:
          version: 0.0.1
        ---
    "},
    "matches 0 times",
)]
fn a_whole_line_pattern_rejects_unmatched_lines(#[case] before: &str, #[case] needle: &str) {
    let suite = Suite::new("pins");
    let root = suite.scenario("whole-line-reject");
    root.file("SKILL.md", before);
    let error = write(root.path(), &[skill_whole_line_pin()], &versions("0.0.2")).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains(needle), "{text}");
    assert_eq!(
        root.read("SKILL.md"),
        before,
        "nothing is written when the pin cannot be rewritten"
    );
}

/// Owning a line does not set how many lines match. The arity does.
#[test]
fn a_whole_line_pattern_counts_lines_the_way_its_arity_says() {
    let suite = Suite::new("pins");
    let root = suite.scenario("whole-line-arity");
    let before = indoc! {"
        version: 0.0.1
        not the line: version: 0.0.1
        version: 0.0.1
    "};
    root.file("pinned.md", before);
    let two = |occurrences| {
        [Pin {
            file: PathBuf::from("pinned.md"),
            tool: None,
            pattern_ids: Vec::new(),
            patterns: vec![PinPattern {
                r#match: "version: {version}".into(),
                occurrences,
                whole_line: true,
            }],
            package: "verctl".into(),
        }]
    };
    let err = write(root.path(), &two(Occurrences::Once), &versions("0.0.2")).unwrap_err();
    assert!(format!("{err:#}").contains("matches 2 times"), "{err:#}");
    assert_eq!(
        root.read("pinned.md"),
        before,
        "an arity the file breaks writes nothing"
    );

    write(
        root.path(),
        &two(Occurrences::Exactly(2)),
        &versions("0.0.2"),
    )
    .unwrap();
    assert_eq!(
        root.read("pinned.md"),
        indoc! {"
            version: 0.0.2
            not the line: version: 0.0.1
            version: 0.0.2
        "},
        "both lines move and the one that only contains the words does not"
    );
}

/// A tool and a pattern in one pin: the structural rewrite for the table
/// mise owns, the pattern for the prose beside it.
#[test]
fn a_tool_and_a_pattern_in_one_pin_both_apply() {
    let suite = Suite::new("pins");
    let root = suite.scenario("tool-and-pattern");
    root.file(
        "mise.toml",
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.1"

            # Consumers run verctl@0.0.1.
        "#},
    );
    let pins = [Pin {
        file: PathBuf::from("mise.toml"),
        tool: Some(VERCTL.into()),
        pattern_ids: Vec::new(),
        patterns: vec![PinPattern {
            r#match: "verctl@{version}".into(),
            occurrences: Occurrences::Once,
            whole_line: false,
        }],
        package: "verctl".into(),
    }];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read("mise.toml"),
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.2"

            # Consumers run verctl@0.0.2.
        "#}
    );
}

#[test]
fn rejects_parent_dir_pins() {
    let err = ensure_inside(Path::new("/tmp"), Path::new("../secret")).unwrap_err();
    assert!(format!("{err:#}").contains("inside the repo"), "{err:#}");
}

#[test]
fn rejects_symlink_pins() {
    let suite = Suite::new("pins");
    let root = suite.scenario("symlink");
    let target = root.file("outside.txt", "x\n");
    let link = root.path().join("mise.release.toml");
    symlink(&target, &link).unwrap();
    let err = ensure_inside(root.path(), Path::new("mise.release.toml")).unwrap_err();
    assert!(format!("{err:#}").contains("symlink"), "{err:#}");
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
