use std::path::PathBuf;

use indoc::indoc;
use verctl_test_support::{SnapshotScope, Suite};

use super::super::write;
use super::{tool_pin, versions};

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
