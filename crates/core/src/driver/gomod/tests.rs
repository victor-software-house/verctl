use indoc::indoc;

use super::{accepts, read, write};

const MODULE: &str = indoc! {"
    // The demo module.
    module example.com/demo // v0.4.0

    go 1.25

    require golang.org/x/text v0.20.0 // indirect
"};

#[test]
fn the_comment_is_the_version() {
    assert_eq!(read(MODULE).unwrap(), "0.4.0");
    let next = write(MODULE, "0.4.1").unwrap();
    assert_eq!(next, MODULE.replace("// v0.4.0", "// v0.4.1"));
    assert_eq!(read(&next).unwrap(), "0.4.1");
}

#[test]
fn no_comment_is_unreleased() {
    let raw = indoc! {"
        module example.com/demo

        go 1.25
    "};
    assert_eq!(read(raw).unwrap(), "0.0.0");
    assert_eq!(
        write(raw, "0.0.1").unwrap(),
        indoc! {"
            module example.com/demo // v0.0.1

            go 1.25
        "}
    );
}

#[test]
fn a_quoted_path_and_crlf_are_kept() {
    let raw = "module \"example.com/demo\" // v1.0.0\r\ngo 1.25\r\n";
    assert_eq!(read(raw).unwrap(), "1.0.0");
    assert_eq!(
        write(raw, "1.0.1").unwrap(),
        "module \"example.com/demo\" // v1.0.1\r\ngo 1.25\r\n"
    );
}

#[test]
fn another_comment_is_not_a_version() {
    let raw = "module example.com/demo // Deprecated: use example.com/next\n";
    let read_err = read(raw).unwrap_err();
    let write_err = write(raw, "1.0.0").unwrap_err();
    insta::assert_snapshot!(
        format!("{read_err:#}"),
        @r#"the go.mod module line carries the comment "Deprecated: use example.com/next", which is not a version; write `// vX.Y.Z` there, or declare a driver"#
    );
    assert_eq!(format!("{write_err:#}"), format!("{read_err:#}"));
}

#[test]
fn a_deprecation_notice_directly_above_refuses_a_version() {
    let raw = indoc! {"
        // Deprecated: use example.com/next.
        module example.com/demo
    "};
    assert_eq!(read(raw).unwrap(), "0.0.0");
    let error = write(raw, "0.0.1").unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"go.mod has a `Deprecated:` comment directly above its module line, and Go would read the `// vX.Y.Z` comment as part of that notice; keep this module's version in a VERSION file, or declare a driver"
    );
    assert!(accepts(raw, "0.0.1").is_err());
    let apart = indoc! {"
        // Deprecated: use example.com/next.

        module example.com/demo
    "};
    assert_eq!(
        write(apart, "0.0.1").unwrap(),
        apart.replace("demo\n", "demo // v0.0.1\n")
    );
    let later_paragraph = indoc! {"
        // The demo module.
        //
        // Deprecated: use example.com/next.
        module example.com/demo
    "};
    let later_err = write(later_paragraph, "0.0.1").unwrap_err();
    assert_eq!(format!("{later_err:#}"), format!("{error:#}"));
    let notice_then_docs = indoc! {"
        // Deprecated: use example.com/next.
        //
        // More docs.
        module example.com/demo
    "};
    assert_eq!(
        write(notice_then_docs, "0.0.1").unwrap(),
        notice_then_docs.replace("demo\n", "demo // v0.0.1\n")
    );
}

#[test]
fn deprecated_mid_paragraph_is_not_a_notice() {
    let raw = indoc! {"
        // The demo module.
        // Deprecated: is not a notice here, as Go reads it.
        module example.com/demo
    "};
    assert_eq!(
        write(raw, "0.0.1").unwrap(),
        raw.replace("demo\n", "demo // v0.0.1\n")
    );
}

#[test]
fn the_major_matches_the_path() {
    let v1 = "module example.com/demo // v1.4.0\n";
    accepts(v1, "1.5.0").unwrap();
    let error = accepts(v1, "2.0.0").unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"go.mod declares module example.com/demo, but version 2.0.0 needs module example.com/demo/v2: Go resolves a module from v2 on only at a path ending in /v<major>; change the module path in the same pull request"
    );
    let v2 = "module example.com/demo/v2 // v2.1.0\n";
    accepts(v2, "2.1.1").unwrap();
    let error = accepts(v2, "3.0.0").unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"go.mod declares module example.com/demo/v2, but version 3.0.0 needs module example.com/demo/v3: Go resolves a module from v2 on only at a path ending in /v<major>; change the module path in the same pull request"
    );
    let error = accepts(v2, "1.9.0").unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"go.mod declares module example.com/demo/v2, but version 1.9.0 needs module example.com/demo: Go resolves a module from v2 on only at a path ending in /v<major>; change the module path in the same pull request"
    );
    accepts("module gopkg.in/yaml.v3 // v3.0.1\n", "3.0.2").unwrap();
}

#[test]
fn a_file_without_a_module_line_fails() {
    let missing = read("go 1.25\n").unwrap_err();
    insta::assert_snapshot!(format!("{missing:#}"), @"go.mod has no module line");
    let block = indoc! {"
        module (
            example.com/demo
        )
    "};
    let block_err = read(block).unwrap_err();
    insta::assert_snapshot!(
        format!("{block_err:#}"),
        @"go.mod declares its module in a block; declare a driver"
    );
}
