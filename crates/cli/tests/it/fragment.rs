//! Fragments in the Changesets format, with their front matter and groups.

use std::fmt;
use std::path::Path;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl::fragment::{Bump, Fragment, Group, is_fragment_path, load_dir, parse_str};

use crate::common::Suite;

fn err_text(result: anyhow::Result<impl fmt::Debug>) -> String {
    match result {
        Ok(value) => panic!("expected error, got {value:?}"),
        Err(error) => format!("{error:#}"),
    }
}

#[test]
fn parses_quoted_and_unquoted_names() {
    let fragment = parse_str(
        indoc! {r#"
            ---
            forkctl: patch
            "@scope/pkg": minor
            ---

            Restore mise.toml when later patches unapply.
        "#},
        "mixed.md",
    )
    .expect("parse");
    assert_eq!(fragment.packages.len(), 2);
    let forkctl = fragment
        .packages
        .iter()
        .find(|package| package.name == "forkctl")
        .expect("forkctl");
    let scoped = fragment
        .packages
        .iter()
        .find(|package| package.name == "@scope/pkg")
        .expect("scoped");
    assert_eq!(forkctl.bump, Bump::Patch);
    assert_eq!(scoped.bump, Bump::Minor);
    assert_eq!(fragment.max_bump(), Bump::Minor);
    assert_eq!(
        fragment.summary,
        "Restore mise.toml when later patches unapply."
    );
}

#[test]
fn accepts_none_and_major() {
    let fragment = parse_str(
        indoc! {"
            ---
            docs: none
            api: major
            ---

            Break the flag.
        "},
        "bumps.md",
    )
    .expect("parse");
    let docs = fragment
        .packages
        .iter()
        .find(|package| package.name == "docs")
        .expect("docs");
    let api = fragment
        .packages
        .iter()
        .find(|package| package.name == "api")
        .expect("api");
    assert_eq!(docs.bump, Bump::None);
    assert_eq!(api.bump, Bump::Major);
    assert_eq!(fragment.max_bump(), Bump::Major);
}

#[test]
fn rejects_unknown_bump() {
    let error = parse_str(
        indoc! {"
            ---
            forkctl: huge
            ---

            Nope.
        "},
        "bad.md",
    )
    .expect_err("unknown bump");
    assert!(format!("{error:#}").contains("unknown bump"), "{error:#}");
}

#[test]
fn rejects_missing_fence() {
    let error = parse_str("just a note\n", "nofence.md").expect_err("fence");
    assert!(
        format!("{error:#}").contains("must start with ---"),
        "{error:#}"
    );
}

#[test]
fn rejects_empty_mapping() {
    let error = parse_str(
        indoc! {"
            ---
            {}
            ---

            Empty.
        "},
        "empty.md",
    )
    .expect_err("empty");
    assert!(format!("{error:#}").contains("no packages"), "{error:#}");
}

#[test]
fn accepts_bom_and_crlf() {
    let raw = "\u{feff}---\r\nforkctl: patch\r\n---\r\n\r\nWindows file.\r\n";
    let fragment = parse_str(raw, "crlf.md").expect("parse");
    assert_eq!(fragment.packages[0].name, "forkctl");
    assert_eq!(fragment.summary, "Windows file.");
}

#[test]
fn rejects_numeric_bump() {
    let error = err_text(parse_str(
        indoc! {"
            ---
            forkctl: 1
            ---

            Number.
        "},
        "num.md",
    ));
    assert_eq!(
        error,
        "num.md:2:10: expected a bump string or `_:` metadata mapping, found integer `1`"
    );
}

#[test]
fn rejects_sequence_front_matter() {
    let error = err_text(parse_str(
        indoc! {"
            ---
            - forkctl
            ---

            List.
        "},
        "list.md",
    ));
    assert!(
        error.contains("list.md:2:1: expected a mapping, found a sequence"),
        "{error}"
    );
}

#[test]
fn body_may_contain_horizontal_rule() {
    let fragment = parse_str(
        indoc! {"
            ---
            forkctl: patch
            ---

            First paragraph.

            ---

            Still the body.
        "},
        "rule.md",
    )
    .expect("parse");
    assert!(fragment.summary.contains("Still the body."));
}

#[test]
fn load_dir_skips_readme_and_missing_dir() {
    let suite = Suite::new("fragment-load-dir");
    let root = suite.scenario("skip");
    assert_eq!(
        load_dir(&root.path().join("missing")).expect("missing"),
        Vec::<Fragment>::new()
    );
    root.file(".changeset/README.md", "not a fragment\n");
    root.file(".changeset/config.json", "{}\n");
    root.file(
        ".changeset/ok.md",
        indoc! {"
            ---
            forkctl: patch
            ---

            Ok.
        "},
    );
    let loaded = load_dir(&root.path().join(".changeset")).expect("load");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].packages[0].name, "forkctl");
}

#[test]
fn load_dir_fails_closed_on_one_bad_file() {
    let suite = Suite::new("fragment-load-dir-bad");
    let root = suite.scenario("bad");
    root.file(
        ".changeset/ok.md",
        indoc! {"
            ---
            forkctl: patch
            ---

            Ok.
        "},
    );
    root.file(".changeset/bad.md", "no fence\n");
    let error = err_text(load_dir(&root.path().join(".changeset")).map(|_| ()));
    assert!(error.contains("must start with ---"), "{error}");
}

#[test]
fn a_group_key_names_the_heading_and_no_package() {
    let fragment = parse_str(
        indoc! {r#"
            ---
            demo: patch
            "verctl:group": fixed
            ---

            Fix the parser.
        "#},
        "grouped.md",
    )
    .expect("parse");
    assert_eq!(fragment.group, Some(Group::Fixed));
    assert_eq!(fragment.packages.len(), 1);
    assert_eq!(fragment.packages[0].name, "demo");
}

#[test]
fn a_fragment_without_a_group_key_is_ungrouped() {
    let fragment = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Fix the parser.
        "},
        "plain.md",
    )
    .expect("parse");
    assert_eq!(fragment.group, None);
}

#[test]
fn an_unknown_group_fails() {
    let text = err_text(parse_str(
        indoc! {r#"
            ---
            demo: patch
            "verctl:group": misc
            ---

            Fix the parser.
        "#},
        "bad.md",
    ));
    assert!(text.contains(r#"unknown verctl:group "misc""#), "{text}");
}

#[test]
fn patch_bang_is_a_breaking_patch_for_its_package_only() {
    let fragment = parse_str(
        indoc! {"
            ---
            demo-core: patch!
            demo-cli: patch
            ---

            Split the config type.
        "},
        "split.md",
    )
    .expect("parse");
    let core = fragment
        .packages
        .iter()
        .find(|package| package.name == "demo-core")
        .unwrap();
    let cli = fragment
        .packages
        .iter()
        .find(|package| package.name == "demo-cli")
        .unwrap();
    assert_eq!((core.bump, core.breaking), (Bump::Patch, true));
    assert_eq!((cli.bump, cli.breaking), (Bump::Patch, false));
    assert_eq!(fragment.max_bump(), Bump::Patch);
}

#[rstest]
#[case::minor(
    "minor!",
    r#"break.md: demo: "minor!": `!` goes only on patch: a minor or major already allows an API break, and none releases nothing"#
)]
#[case::major(
    "major!",
    r#"break.md: demo: "major!": `!` goes only on patch: a minor or major already allows an API break, and none releases nothing"#
)]
#[case::none(
    "none!",
    r#"break.md: demo: "none!": `!` goes only on patch: a minor or major already allows an API break, and none releases nothing"#
)]
fn the_breaking_mark_goes_only_on_patch(#[case] raw: &str, #[case] expected: &str) {
    let text = err_text(parse_str(
        &formatdoc! {"
            ---
            demo: {raw}
            ---

            Break the API.
        "},
        "break.md",
    ));
    assert_eq!(text, expected);
}

#[test]
fn structured_meta_block_parses_all_fields() {
    let parsed = parse_str(
        indoc! {r#"
            ---
            demo: minor
            _:
              kind: perf
              scope: parser
              highlight: true
              prerelease_only: false
              supersedes:
                - old-parser
              stable_summary: "Faster YAML parser"
              migration: |
                No manual steps required.
            ---

            Speed up YAML frontmatter parsing.
        "#},
        ".changeset/fast-parser.md",
    )
    .expect("meta fragment");
    assert_eq!(parsed.group, Some(Group::Performance));
    assert_eq!(parsed.meta.scope.as_deref(), Some("parser"));
    assert!(parsed.meta.highlight);
    assert!(!parsed.meta.prerelease_only);
    assert_eq!(parsed.meta.supersedes, ["old-parser"]);
    assert_eq!(
        parsed.meta.stable_summary.as_deref(),
        Some("Faster YAML parser")
    );
    assert_eq!(parsed.stem(), Some("fast-parser"));

    let conflict = err_text(parse_str(
        indoc! {r#"
            ---
            demo: patch
            "verctl:group": fixed
            _:
              kind: security
            ---

            Both set.
        "#},
        "conflict.md",
    ));
    assert_eq!(
        conflict,
        "conflict.md: set either verctl:group or `_.kind`, not both"
    );

    let self_ref = err_text(parse_str(
        indoc! {"
            ---
            demo: patch
            _:
              supersedes:
                - same
            ---

            Self supersede.
        "},
        ".changeset/same.md",
    ));
    assert_eq!(
        self_ref,
        r#".changeset/same.md: _.supersedes cannot reference its own fragment "same""#
    );
}

#[rstest]
#[case::readme(".changeset/README.md")]
#[case::config(".changeset/config.md")]
#[case::release_header(".changeset/RELEASE_HEADER.md")]
#[case::agents(".changeset/AGENTS.md")]
#[case::claude(".changeset/CLAUDE.md")]
#[case::gemini(".changeset/GEMINI.md")]
fn guide_files_are_not_fragment_paths(#[case] path: &str) {
    assert!(!is_fragment_path(Path::new(path)), "{path}");
}

#[test]
fn regular_markdown_under_changeset_is_a_fragment_path() {
    assert!(is_fragment_path(Path::new(".changeset/real-fix.md")));
}
