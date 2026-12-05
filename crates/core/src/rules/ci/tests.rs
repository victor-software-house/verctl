use verctl_test_support::Suite;

use super::plan;
use crate::config::Config;

fn load(yaml: &str) -> Config {
    Config::parse(yaml).expect("parse")
}

const PACKAGE: &str = indoc::indoc! {"
    packages:
      - name: verctl
        path: Cargo.toml
"};

const REGISTRY: &str = indoc::indoc! {"
    packages:
      - name: verctl
        path: Cargo.toml

    runners:
      linux:
        labels: [ubuntu-26.04]
      macos:
        labels: [macos-latest]
      big:
        labels: [self-hosted, linux, x64]
"};

fn with(extra: &str) -> Config {
    load(&format!("{REGISTRY}{extra}"))
}

#[test]
fn no_ci_section_is_one_verify_on_ubuntu_latest() {
    let planned = plan(&load(PACKAGE)).unwrap();
    assert_eq!(planned.matrix.include.len(), 1);
    assert_eq!(planned.matrix.include[0].id, "verify");
    assert_eq!(planned.matrix.include[0].name, "verify");
    assert_eq!(planned.matrix.include[0].labels, ["ubuntu-26.04"]);
}

#[test]
fn a_job_with_no_runners_takes_the_default_machine() {
    let planned = plan(&with(indoc::indoc! {"
        ci:
          verify: {}
    "}))
    .unwrap();
    assert_eq!(planned.matrix.include[0].labels, ["ubuntu-26.04"]);
    assert_eq!(planned.matrix.include[0].name, "verify");
}

#[test]
fn one_machine_with_three_labels_is_one_check() {
    let planned = plan(&with(indoc::indoc! {"
        ci:
          verify:
            runners: [big]
    "}))
    .unwrap();
    assert_eq!(planned.matrix.include.len(), 1);
    assert_eq!(planned.matrix.include[0].name, "verify");
    assert_eq!(
        planned.matrix.include[0].labels,
        ["self-hosted", "linux", "x64"]
    );
}

#[test]
fn two_machines_fan_one_job_into_two_named_checks() {
    let planned = plan(&with(indoc::indoc! {"
        ci:
          verify:
            runners: [linux, macos]
    "}))
    .unwrap();
    assert_eq!(planned.matrix.include.len(), 2);
    assert!(planned.matrix.include.iter().all(|row| row.id == "verify"));
    assert_eq!(
        planned
            .matrix
            .include
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["verify (linux)", "verify (macos)"]
    );
}

#[test]
fn separate_jobs_stay_separate_checks() {
    let planned = plan(&with(indoc::indoc! {"
        ci:
          audit:
            runners: [linux]
          verify:
            runners: [macos]
    "}))
    .unwrap();
    assert_eq!(
        planned
            .matrix
            .include
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["audit", "verify"]
    );
}

#[test]
fn an_undeclared_machine_is_rejected() {
    let err = plan(&with(indoc::indoc! {"
        ci:
          verify:
            runners: [windows]
    "}))
    .unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @r#"ci job "verify": machine "windows" is not declared in runners (declared: big, linux, macos)"#);
}

#[test]
fn an_empty_runners_list_is_rejected() {
    let err = plan(&with(indoc::indoc! {"
        ci:
          verify:
            runners: []
    "}))
    .unwrap_err();
    assert!(
        format!("{err:#}").contains("at least one machine"),
        "{err:#}"
    );
}

#[test]
fn a_build_field_is_not_a_ci_field() {
    let err = Config::parse(&format!(
        "{REGISTRY}{}",
        indoc::indoc! {"
            ci:
              verify:
                triple: x86_64-unknown-linux-gnu
        "}
    ))
    .unwrap_err();
    assert!(format!("{err:#}").contains("triple"), "{err:#}");
}

#[test]
fn a_label_is_not_a_machine_name() {
    let err = plan(&with(indoc::indoc! {"
        ci:
          verify:
            runners: [ubuntu-26.04]
    "}))
    .unwrap_err();
    assert!(
        format!("{err:#}").contains("not declared in runners"),
        "{err:#}"
    );
}

#[test]
fn github_output_is_one_matrix_assignment() {
    let planned = plan(&load(PACKAGE)).unwrap();
    let suite = Suite::new("ci-rules");
    let root = suite.scenario("single-matrix");
    let out = root.path().join("out");
    super::write_github_output(&planned, &out).unwrap();
    let text = root.read("out");
    let matrix_line = text
        .lines()
        .find(|line| line.starts_with("matrix="))
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(matrix_line.trim_start_matches("matrix=")).unwrap();
    let first = &json["include"][0];
    assert_eq!(first["id"], "verify");
    assert_eq!(first["name"], "verify");
    assert_eq!(first["labels"][0], "ubuntu-26.04");
    assert_eq!(text.lines().count(), 1, "{text}");
}

#[test]
fn github_output_keeps_what_an_earlier_step_wrote() {
    let planned = plan(&load(PACKAGE)).unwrap();
    let suite = Suite::new("ci-rules");
    let root = suite.scenario("keeps-earlier");
    let out = root.file("out", "earlier=kept\n");
    super::write_github_output(&planned, &out).unwrap();
    let text = root.read("out");
    assert!(text.starts_with("earlier=kept\n"), "{text}");
    assert!(text.contains("matrix={"), "{text}");
}

#[test]
fn github_output_does_not_fuse_onto_an_unterminated_line() {
    let planned = plan(&load(PACKAGE)).unwrap();
    let suite = Suite::new("ci-rules");
    let root = suite.scenario("unterminated-line");
    let out = root.file("out", "earlier=kept");
    super::write_github_output(&planned, &out).unwrap();
    let text = root.read("out");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "earlier=kept");
    assert!(lines[1].starts_with("matrix={"), "{text}");
}
