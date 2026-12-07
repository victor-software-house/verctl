use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl::config::Config;
use verctl::fragment::parse_str;
use verctl::prepare;

use crate::common;
use crate::common::{SnapshotScope, Suite};

/// The stock driver for `pyproject.toml` moves `project.version` and nothing
/// else, comments and layout included.
#[test]
fn pyproject_changes_only_the_version() {
    let raw = indoc! {r#"
        [project]
        name = "demo"
        version = "0.3.1" # released by verctl
        dependencies = ["httpx>=0.27"]

        [tool.uv]
        dev-dependencies = []
    "#};
    let suite = Suite::new("bump-pyproject");
    let root = suite.scenario("pyproject");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: pyproject.toml
                publisher: none
        "},
    );
    root.file("pyproject.toml", raw);
    root.file("uv.lock", "version = 1\n");
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(
        (plan[0].from.as_str(), plan[0].to.as_str()),
        ("0.3.1", "0.3.2")
    );
    assert_eq!(plan[0].driver.after(), Some("uv lock"));
    prepare::apply_plan(&plan).expect("apply");
    assert_eq!(
        root.read("pyproject.toml"),
        raw.replace(r#""0.3.1""#, r#""0.3.2""#)
    );
}

/// A version the build backend computes is not verctl's to bump, so the
/// plan stops and says what would make it so.
#[test]
fn a_dynamic_python_version_fails_the_plan() {
    let suite = Suite::new("bump-dynamic-python");
    let root = suite.scenario("dynamic");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: pyproject.toml
                publisher: none
        "},
    );
    root.file(
        "pyproject.toml",
        indoc! {r#"
            [project]
            name = "demo"
            dynamic = ["version"]
        "#},
    );
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let error = prepare::plan(&config, &[fragment], root.path()).expect_err("dynamic");
    SnapshotScope::new()
        .path(root.path(), "<root>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{error:#}"),
                @"package demo: <root>/pyproject.toml: project.dynamic lists version, so the build backend sets it and verctl cannot; write a static project.version, keep the version in a VERSION file, or declare a driver"
            );
        });
}

/// Plan and apply one `bump` fragment for `demo`, whose version lives in
/// `module`, a `go.mod`; returns the plan and the file afterwards. Only the
/// plan and its writes return an error, so a test that expects one cannot
/// pass on a broken fixture.
fn bump_go_module(module: &str, bump: &str) -> anyhow::Result<(Vec<prepare::PlanEntry>, String)> {
    let suite = Suite::new("bump-go-module");
    let root = suite.scenario("go");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: go.mod
        "},
    );
    root.file("go.mod", module);
    let config = Config::load(&config_path).expect("load");
    let fragment = formatdoc! {"
        ---
        demo: {bump}
        ---

        Change.
    "};
    let fragment = parse_str(&fragment, "a.md").expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path())?;
    prepare::apply_plan(&plan)?;
    let after = root.read("go.mod");
    Ok((plan, after))
}

#[test]
fn a_go_module_bumps_its_module_line() {
    let module = indoc! {"
        module example.com/demo // v0.4.0

        go 1.25
    "};
    let (plan, after) = bump_go_module(module, "patch").expect("plan");
    assert_eq!(
        (plan[0].from.as_str(), plan[0].to.as_str()),
        ("0.4.0", "0.4.1")
    );
    assert_eq!(plan[0].driver.after(), None);
    assert_eq!(after, module.replace("// v0.4.0", "// v0.4.1"));
}

#[test]
fn a_go_module_with_no_comment_starts_at_0_0_0() {
    let (plan, after) = bump_go_module(
        indoc! {"
            module example.com/demo

            go 1.25
        "},
        "patch",
    )
    .expect("plan");
    assert_eq!(plan[0].to, "0.0.1");
    assert_eq!(
        after,
        indoc! {"
            module example.com/demo // v0.0.1

            go 1.25
        "}
    );
}

/// The plan refuses before anything is written, so `version --dry-run`
/// refuses too.
#[test]
fn a_go_major_needs_the_module_path() {
    let error = bump_go_module("module example.com/demo // v1.4.0\n", "major").expect_err("v2");
    assert!(
        format!("{error:#}").contains("example.com/demo/v2"),
        "{error:#}"
    );
    let (plan, _) =
        bump_go_module("module example.com/demo/v2 // v2.1.0\n", "patch").expect("plan");
    assert_eq!(plan[0].to, "2.1.1");
}

/// Plan and apply one `patch` fragment for `templates`, whose version lives
/// in `VERSION`; `None` leaves the file missing. Returns the plan and the
/// file afterwards. Only the plan and its writes return an error, as in
/// [`bump_go_module`].
fn bump_version_file(raw: Option<&str>) -> anyhow::Result<(Vec<prepare::PlanEntry>, String)> {
    let suite = Suite::new("bump-version-file");
    let root = suite.scenario("version");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: templates
                path: VERSION
        "},
    );
    if let Some(raw) = raw {
        root.file("VERSION", raw);
    }
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            templates: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path())?;
    prepare::apply_plan(&plan)?;
    let after = root.read("VERSION");
    Ok((plan, after))
}

#[test]
fn a_version_file_holds_only_the_version() {
    let (plan, after) = bump_version_file(Some("0.0.75\n")).expect("plan");
    assert_eq!(
        (plan[0].from.as_str(), plan[0].to.as_str()),
        ("0.0.75", "0.0.76")
    );
    assert_eq!(after, "0.0.76\n");
    let (_, after) = bump_version_file(Some("1.2.3")).expect("no newline");
    assert_eq!(after, "1.2.4\n");
}

#[test]
fn a_missing_version_file_starts_at_0_0_0() {
    let (plan, after) = bump_version_file(None).expect("plan");
    assert_eq!(plan[0].from, "0.0.0");
    assert_eq!(after, "0.0.1\n");
}

#[rstest]
#[case::prefixed_word("version 1.2.3\n")]
#[case::trailing_notes(indoc! {"
    1.2.3
    notes
"})]
fn a_version_file_with_more_than_a_version_fails(#[case] raw: &str) {
    let error = bump_version_file(Some(raw)).expect_err(raw);
    assert!(format!("{error:#}").contains("VERSION"), "{raw}: {error:#}");
}

/// A `VERSION` path whose directory is missing is a wrong path, so it is never
/// a new package. The plan fails before `version` writes anything.
#[test]
fn a_version_file_in_a_missing_directory_fails() {
    let suite = Suite::new("bump-version-missing-dir");
    let root = suite.scenario("missing");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: setup
                path: actions/setup/VERSION
        "},
    );
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            setup: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let error = prepare::plan(&config, &[fragment], root.path()).expect_err("plan");
    SnapshotScope::new()
        .path(root.path(), "<root>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{error:#}"),
                @"package setup: <root>/actions/setup/VERSION: <root>/actions/setup/VERSION: No such file or directory (os error 2)"
            );
        });
}

/// A reusable workflow is a package of one file: `marker: true` moves its one
/// `# version:` line and nothing else, and needs no publisher.
#[test]
fn a_marker_line_versions_a_single_file() {
    let suite = Suite::new("bump-marker-line");
    let root = suite.scenario("marker");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: ci
                path: .github/workflows/ci.yml
                marker: true
                changelog: .github/workflows/ci.CHANGELOG.md
        "},
    );
    let workflow = indoc! {"
        # version: 1.2.0
        name: CI
        on:
          workflow_call:
    "};
    root.file(".github/workflows/ci.yml", workflow);
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            ci: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].to, "1.2.1");
    prepare::apply_plan(&plan).expect("apply");
    assert_eq!(
        root.read(".github/workflows/ci.yml"),
        workflow.replace("1.2.0", "1.2.1")
    );
}
