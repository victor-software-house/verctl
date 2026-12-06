use std::os::unix::fs::symlink;

use indoc::indoc;
use verctl_test_support::{SnapshotScope, Suite};

use super::super::*;
use super::{VERCTL, tool_pin, versions};
use crate::config::Occurrences;

#[test]
fn updates_the_named_tool_and_keeps_siblings() {
    let suite = Suite::new("pins");
    let root = suite.scenario("tool-siblings");
    root.file(
        "mise.release.toml",
        indoc! {r#"
            [tools]
            leftover = "1"
            "github:victor-software-house/verctl" = "0.0.1"
        "#},
    );
    let pins = [tool_pin("mise.release.toml", "verctl")];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read("mise.release.toml"),
        indoc! {r#"
            [tools]
            leftover = "1"
            "github:victor-software-house/verctl" = "0.0.2"
        "#}
    );
}

/// A tool entry with options and comments keeps every byte but its
/// version.
#[test]
fn a_tool_entry_with_options_and_comments_keeps_them() {
    let suite = Suite::new("pins");
    let root = suite.scenario("tool-options");
    root.file(
        "mise.release.toml",
        indoc! {r#"
            [tools]
            # the release tool
            "github:victor-software-house/verctl" = { version = "0.0.1", os = ["linux"] } # pinned
            node = "22" # untouched
        "#},
    );
    let pins = [tool_pin("mise.release.toml", "verctl")];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read("mise.release.toml"),
        indoc! {r#"
            [tools]
            # the release tool
            "github:victor-software-house/verctl" = { version = "0.0.2", os = ["linux"] } # pinned
            node = "22" # untouched
        "#}
    );
}

#[test]
fn a_tool_table_keeps_its_options() {
    let suite = Suite::new("pins");
    let root = suite.scenario("tool-table");
    root.file(
        "mise.release.toml",
        indoc! {r#"
            [tools."github:victor-software-house/verctl"]
            version = "0.0.1" # pinned
            os = ["linux"]
        "#},
    );
    let pins = [tool_pin("mise.release.toml", "verctl")];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read("mise.release.toml"),
        indoc! {r#"
            [tools."github:victor-software-house/verctl"]
            version = "0.0.2" # pinned
            os = ["linux"]
        "#}
    );
}

#[test]
fn skips_when_the_package_is_not_in_the_plan() {
    let suite = Suite::new("pins");
    let root = suite.scenario("unbumped-tool");
    let before = indoc! {r#"
        [tools]
        "github:victor-software-house/verctl" = "0.0.1"
    "#};
    root.file("mise.release.toml", before);
    let pins = [tool_pin("mise.release.toml", "other")];
    assert_eq!(
        write(root.path(), &pins, &versions("0.0.2")).unwrap(),
        Vec::<PathBuf>::new()
    );
    assert_eq!(root.read("mise.release.toml"), before);
}

/// A tool entry and the includes that fetch it, in one file, at once.
/// A sibling repo's include in that file is not ours to move.
#[test]
fn a_tool_entry_and_its_own_includes_move_together() {
    let suite = Suite::new("pins");
    let root = suite.scenario("tool-includes");
    root.file(
        "mise.toml",
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.1"

            [task_config]
            includes = [
              "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v1.2.3",
              "git::https://github.com/victor-software-house/qctl.git//tasks/q?ref=v0.0.1",
            ]
        "#},
    );
    let pins = [tool_pin("mise.toml", "verctl")];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read("mise.toml"),
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.2"

            [task_config]
            includes = [
              "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.0.2",
              "git::https://github.com/victor-software-house/qctl.git//tasks/q?ref=v0.0.1",
            ]
        "#}
    );
}

/// An include whose ref is a prerelease is a whole version, so the pin
/// moves it to the new version and no tail of the old one stays behind.
#[test]
fn an_include_with_a_prerelease_ref_moves_whole_to_the_next_version() {
    let suite = Suite::new("pins");
    let root = suite.scenario("prerelease-ref");
    root.file(
        "mise.toml",
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.8.0-rc.1"

            [task_config]
            includes = [
              "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.8.0-rc.1",
            ]
        "#},
    );
    write(
        root.path(),
        &[tool_pin("mise.toml", "verctl")],
        &versions("0.8.0"),
    )
    .unwrap();
    assert_eq!(
        root.read("mise.toml"),
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.8.0"

            [task_config]
            includes = [
              "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v0.8.0",
            ]
        "#}
    );
}

/// A ref that starts with a digit and is not a whole version is not ours
/// to move. Moving its numeric head would leave the tail on a tag of
/// another release. So the pin fails and the file stays as it was.
#[test]
fn an_include_with_a_ref_that_is_not_a_version_fails_instead_of_half_rewriting() {
    let suite = Suite::new("pins");
    let root = suite.scenario("bad-ref");
    let before = indoc! {r#"
        [tools]
        "github:victor-software-house/verctl" = "0.0.1"

        [task_config]
        includes = [
          "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=v1.2.3_local",
        ]
    "#};
    root.file("mise.toml", before);
    let err = write(
        root.path(),
        &[tool_pin("mise.toml", "verctl")],
        &versions("0.0.2"),
    )
    .unwrap_err();
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{err:#}"), @r#"pin <root>/mise.toml: "/verctl.git//tasks/ver?ref=v1.2.3_local" pins v1.2.3_local, which is not a version this rewrites"#);
    assert_eq!(root.read("mise.toml"), before);
}

/// The ref ends at the next query separator: a parameter after it is
/// not part of the version and stays as it was.
#[test]
fn a_ref_ends_at_the_next_query_separator() {
    let suite = Suite::new("pins");
    let root = suite.scenario("query-separator");
    root.file(
        "mise.toml",
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.1"

            [task_config]
            includes = [
              "git::https://github.com/victor-software-house/verctl.git//a?ref=v0.0.1&depth=1",
              "git::https://github.com/victor-software-house/verctl.git//b?ref=v0.0.1#x",
              "git::https://github.com/victor-software-house/verctl.git//c?ref=v0.0.1;y",
            ]
        "#},
    );
    write(
        root.path(),
        &[tool_pin("mise.toml", "verctl")],
        &versions("0.0.2"),
    )
    .unwrap();
    assert_eq!(
        root.read("mise.toml"),
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.2"

            [task_config]
            includes = [
              "git::https://github.com/victor-software-house/verctl.git//a?ref=v0.0.2&depth=1",
              "git::https://github.com/victor-software-house/verctl.git//b?ref=v0.0.2#x",
              "git::https://github.com/victor-software-house/verctl.git//c?ref=v0.0.2;y",
            ]
        "#}
    );
}

/// A TOML array with no space after the comma: only the quote and comma
/// separate our include from the next repo's.
#[test]
fn one_include_ends_where_the_next_begins() {
    let suite = Suite::new("pins");
    let root = suite.scenario("tight-array");
    root.file(
        "mise.toml",
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.1"
            [task_config]
            includes = ["git::https://example.com/verctl.git//a?ref=v0.0.1","git::https://example.com/qctl.git//b?ref=v0.0.1"]
        "#},
    );
    let pins = [tool_pin("mise.toml", "verctl")];
    write(root.path(), &pins, &versions("0.0.2")).unwrap();
    assert_eq!(
        root.read("mise.toml"),
        indoc! {r#"
            [tools]
            "github:victor-software-house/verctl" = "0.0.2"
            [task_config]
            includes = ["git::https://example.com/verctl.git//a?ref=v0.0.2","git::https://example.com/qctl.git//b?ref=v0.0.1"]
        "#}
    );
}

/// A line-owning spelling anchors on the line and ignores the text next to
/// it. Every case here is the same pattern against a different document.
/// Only the neighbourhood changes.
#[test]
fn a_whole_line_pattern_owns_its_line_and_nothing_else() {
    let cases = [
        (
            "the line moves, and the key after it is irrelevant",
            indoc! {"
                ---
                name: demo
                version: 0.0.1
                files: [a.md]
                ---
            "},
            Ok(indoc! {"
                ---
                name: demo
                version: 0.0.2
                files: [a.md]
                ---
            "}),
        ),
        (
            "the same words inside a sentence are not the line",
            indoc! {"
                ---
                version: 0.0.1
                ---

                Write version: 9.9.9 when you mean the tool's own.
            "},
            Ok(indoc! {"
                ---
                version: 0.0.2
                ---

                Write version: 9.9.9 when you mean the tool's own.
            "}),
        ),
        (
            "a tail the version does not cover leaves the line unmatched",
            indoc! {"
                ---
                version: 0.0.1_local
                ---
            "},
            Err("matches 0 times"),
        ),
        (
            "a line ends where the file says it does, CRLF included",
            "---\r\nversion: 0.0.1\r\n---\r\n",
            Ok("---\r\nversion: 0.0.2\r\n---\r\n"),
        ),
        (
            "an indented key is a line that starts with something else",
            indoc! {"
                ---
                tool:
                  version: 0.0.1
                ---
            "},
            Err("matches 0 times"),
        ),
    ];
    let suite = Suite::new("pins");
    for (index, (scenario, before, expected)) in cases.into_iter().enumerate() {
        let root = suite.scenario(&format!("whole-line-{index}"));
        root.file("SKILL.md", before);
        let pins = [Pin {
            file: PathBuf::from("SKILL.md"),
            tool: None,
            pattern_ids: Vec::new(),
            patterns: vec![PinPattern {
                r#match: "version: {version}".into(),
                occurrences: Occurrences::Once,
                whole_line: true,
            }],
            package: "verctl".into(),
        }];
        match (write(root.path(), &pins, &versions("0.0.2")), expected) {
            (Ok(_), Ok(after)) => {
                assert_eq!(root.read("SKILL.md"), after, "{scenario}");
            }
            (Err(error), Err(needle)) => {
                let text = format!("{error:#}");
                assert!(text.contains(needle), "{scenario}: {text}");
                assert_eq!(
                    root.read("SKILL.md"),
                    before,
                    "{scenario}: nothing is written when the pin cannot be rewritten"
                );
            }
            (outcome, _) => panic!("{scenario}: {outcome:?}"),
        }
    }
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
fn a_tool_pin_needs_the_table_it_names() {
    let suite = Suite::new("pins");
    let root = suite.scenario("missing-table");
    let before = indoc! {r#"
        [tools]
        leftover = "1"
    "#};
    root.file("mise.release.toml", before);
    let err = write(
        root.path(),
        &[tool_pin("mise.release.toml", "verctl")],
        &versions("0.0.2"),
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("has no tools."), "{err:#}");
    assert_eq!(root.read("mise.release.toml"), before);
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
