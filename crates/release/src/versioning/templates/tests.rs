mod discovery;
mod schema;

use std::path::PathBuf;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl_core::config::{Config, Templates};
use verctl_test_support::{Suite, TestRepo};

use super::{Drift, drift, plan, write};

/// The one template every version case below renders.
const TEMPLATE: &str = indoc! {r#"
    {%- set path = "tasks/ver" -%}
    #!/usr/bin/env bash
    #MISE tools = { "packslip:victor-software-house/verctl" = "{{ versions["verctl"] }}", "cargo:ctl-core" = "{{ versions["ctl-core"] }}" }

    exec verctl "$@"
"#};

/// The one served file every version case below starts from.
const BEFORE: &str = indoc! {r#"
    #!/usr/bin/env bash
    #MISE tools = { "packslip:victor-software-house/verctl" = "0.0.1", "cargo:ctl-core" = "1.0.0" }

    exec verctl "$@"
"#};

const SERVED: &str = "tasks/ver/ver";
const TEMPLATE_PATH: &str = ".config/templates/ver.jinja";

/// What a release does to `BEFORE`: the exact bytes, or the failure.
#[derive(Clone, Copy)]
enum Outcome {
    Serves(&'static str),
    Fails(&'static str),
}

fn versions(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, version)| ((*name).to_owned(), (*version).to_owned()))
        .collect()
}

/// A repo whose index contains exactly `files`, each with the given body.
fn repo<'suite>(suite: &'suite Suite, name: &str, files: &[(&str, &str)]) -> TestRepo<'suite> {
    let root = TestRepo::init(suite.scenario(name));
    for (path, body) in files {
        root.file(path, body);
        root.git(&["add", "-f", "--", path]);
    }
    root
}

fn read(root: &TestRepo<'_>, path: &str) -> String {
    root.root().read(path)
}

/// One template, one before, many releases: each asserted whole.
#[rstest]
#[case::both_packages_move(
    &[("verctl", "0.0.2"), ("ctl-core", "1.2.3")],
    Outcome::Serves(indoc! {r#"
        #!/usr/bin/env bash
        #MISE tools = { "packslip:victor-software-house/verctl" = "0.0.2", "cargo:ctl-core" = "1.2.3" }

        exec verctl "$@"
    "#}),
)]
#[case::only_the_tool_moves(
    &[("verctl", "1.0.0"), ("ctl-core", "1.0.0")],
    Outcome::Serves(indoc! {r#"
        #!/usr/bin/env bash
        #MISE tools = { "packslip:victor-software-house/verctl" = "1.0.0", "cargo:ctl-core" = "1.0.0" }

        exec verctl "$@"
    "#}),
)]
#[case::unchanged_release_serves_same_bytes(
    &[("verctl", "0.0.1"), ("ctl-core", "1.0.0")],
    Outcome::Serves(BEFORE),
)]
#[case::missing_package(&[("verctl", "0.0.2")], Outcome::Fails(TEMPLATE_PATH))]
#[case::no_packages(&[], Outcome::Fails(TEMPLATE_PATH))]
fn one_template_serves_every_release_exactly(
    #[case] pairs: &[(&str, &str)],
    #[case] outcome: Outcome,
) {
    let suite = Suite::new("templates-releases");
    let root = repo(
        &suite,
        "case",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    let result = write(root.path(), &Templates::default(), &[], &versions(pairs));
    match outcome {
        Outcome::Serves(after) => {
            assert_eq!(result.unwrap(), [root.path().join(SERVED)]);
            assert_eq!(read(&root, SERVED), after);
        }
        Outcome::Fails(named) => {
            let report = format!("{:#}", result.unwrap_err());
            assert!(report.contains(named), "{report}");
            assert_eq!(read(&root, SERVED), BEFORE);
        }
    }
    assert_eq!(read(&root, TEMPLATE_PATH), TEMPLATE);
}

/// The Version PR is regenerated on every push to main, so a second render
/// of the same versions must produce the same bytes.
#[test]
fn rendering_twice_serves_the_same_bytes() {
    let suite = Suite::new("templates-idempotent");
    let root = repo(
        &suite,
        "twice",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    let moved = versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);
    write(root.path(), &Templates::default(), &[], &moved).unwrap();
    let once = read(&root, SERVED);
    write(root.path(), &Templates::default(), &[], &moved).unwrap();
    assert_eq!(read(&root, SERVED), once);
}

#[test]
fn a_plan_reports_the_served_file_without_writing_it() {
    let suite = Suite::new("templates-plan");
    let root = repo(
        &suite,
        "plan",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    assert_eq!(
        plan(
            root.path(),
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
        )
        .unwrap(),
        [root.path().join(SERVED)]
    );
    assert_eq!(read(&root, SERVED), BEFORE);
}

#[test]
fn a_broken_template_fails_before_writing_the_served_file() {
    let suite = Suite::new("templates-broken");
    let root = repo(
        &suite,
        "broken",
        &[(TEMPLATE_PATH, "pin {{ versions[\n"), (SERVED, BEFORE)],
    );
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains(TEMPLATE_PATH),
        "broken template error must name {TEMPLATE_PATH}: {error:#}"
    );
    assert_eq!(read(&root, SERVED), BEFORE);
}

/// `check` compares each served file with its rendering and names every
/// one that differs, a missing file included.
#[test]
fn drift_names_each_served_file_that_differs() {
    let suite = Suite::new("templates-drift");
    let current = versions(&[("verctl", "0.0.1"), ("ctl-core", "1.0.0")]);
    let root = repo(
        &suite,
        "drift",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current).unwrap(),
        Vec::<Drift>::new()
    );
    root.file(SERVED, BEFORE.replace("0.0.1", "0.0.9"));
    let expected = [Drift {
        target: PathBuf::from(SERVED),
        template: PathBuf::from(TEMPLATE_PATH),
    }];
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current).unwrap(),
        expected
    );
    root.root().remove(SERVED);
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current).unwrap(),
        expected
    );
}

/// A template and a `pins` entry that claim one file stop the run before
/// anything is written.
/// The same file spelled with a leading `./` on either side still has two
/// owners.
#[rstest]
#[case::exact(SERVED, "tasks/ver", "tasks/ver/ver")]
#[case::dotted_pin("./tasks/ver/ver", "tasks/ver", "tasks/ver/ver")]
#[case::dotted_template(SERVED, "./tasks/ver", "./tasks/ver/ver")]
fn a_target_a_pin_also_rewrites_is_refused(
    #[case] pin_file: &str,
    #[case] template_dir: &str,
    #[case] expected_target: &str,
) {
    let suite = Suite::new("templates-pin-conflict");
    let template = TEMPLATE.replace(r#""tasks/ver""#, &format!(r#""{template_dir}""#));
    let root = repo(
        &suite,
        "case",
        &[(TEMPLATE_PATH, &template), (SERVED, BEFORE)],
    );
    let parsed = Config::parse(&formatdoc! {"
        packages:
          - name: verctl
            path: Cargo.toml
        pins:
          - file: {pin_file}
            tool: verctl
            package: verctl
    "})
    .unwrap();
    let error = write(
        root.path(),
        &Templates::default(),
        &parsed.pins,
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
    )
    .unwrap_err();
    assert_eq!(
        format!("{error:#}"),
        format!(
            "{expected_target} has two owners: template {TEMPLATE_PATH} renders it, and the pins entry for {pin_file} (package verctl) rewrites it; keep one"
        ),
        "{pin_file}"
    );
    assert_eq!(read(&root, SERVED), BEFORE, "{pin_file}");
}

/// Two templates targeting the same file fail before any file is written,
/// naming the target and both templates, even when one uses a leading `./`.
#[test]
fn two_templates_targeting_one_file_are_refused() {
    let suite = Suite::new("templates-duplicate");
    let second = indoc! {r#"
        {%- set path = "./tasks/ver" -%}
        {%- set name = "ver" -%}
        #!/usr/bin/env bash
        exec verctl "$@"
    "#};
    let second_path = ".config/templates/ver-copy.jinja";
    let root = repo(
        &suite,
        "dup",
        &[
            (TEMPLATE_PATH, TEMPLATE),
            (second_path, second),
            (SERVED, BEFORE),
        ],
    );
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
    )
    .unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"tasks/ver/ver has two owners: templates .config/templates/ver-copy.jinja and .config/templates/ver.jinja both render it; keep one"
    );
    assert_eq!(read(&root, SERVED), BEFORE);
}
