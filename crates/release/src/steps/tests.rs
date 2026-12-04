use std::fs;

use indoc::indoc;
use tempfile::{NamedTempFile, TempDir};
use verctl_core::config::StepSpec;

use super::{
    PACKAGE_ENV, PLAN_ENV, PREVIOUS_VERSION_ENV, RELEASE_COMMIT_ENV, StepOutcome, StepPlan,
    StepPlanPackage, StepTarget, TAG_ENV, VERSION_ENV, WritePolicy, run_released_step, run_step,
    write_plan_file,
};
use crate::test_git;

fn init_repo() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    fs::write(dir.path().join("README.md"), "# demo\n").expect("write README");
    fs::create_dir_all(dir.path().join("src")).expect("create src");
    fs::write(
        dir.path().join("src/version.rs"),
        indoc! {r#"
            pub const V: &str = "0.1.0";
        "#},
    )
    .expect("write version.rs");
    test_git::init(dir.path());
    test_git::commit_all(dir.path(), "init");
    dir
}

fn sh_step(script: &str, writes: &[&str], check: Option<&[&str]>) -> StepSpec {
    let mut step = StepSpec::default();
    step.run = Some(vec!["sh".to_owned(), "-c".to_owned(), script.to_owned()]);
    step.writes = writes.iter().map(|path| (*path).to_owned()).collect();
    step.check = check.map(|argv| argv.iter().map(|part| (*part).to_owned()).collect());
    step
}

fn sample_plan() -> NamedTempFile {
    let mut pkg = StepPlanPackage::new("demo", "0.2.0", "Cargo.toml");
    pkg.previous_version = Some("0.1.0".to_owned());
    pkg.tag = Some("v0.2.0".to_owned());
    pkg.commit = Some("deadbeef".to_owned());
    write_plan_file(&StepPlan::new(vec![pkg])).expect("write plan")
}

#[test]
fn step_receives_plan_and_package_env_and_allows_declared_writes() {
    let repo = init_repo();
    let plan = sample_plan();
    let script = indoc! {r#"
        set -eu
        test -f "$VERCTL_PLAN"
        printf '%s|%s|%s|%s|%s\n' \
          "$VERCTL_PACKAGE" "$VERCTL_VERSION" "$VERCTL_PREVIOUS_VERSION" \
          "$VERCTL_TAG" "$VERCTL_RELEASE_COMMIT" > src/version.rs
    "#};
    let step = sh_step(script, &["src/version.rs"], None);
    let mut target = StepTarget::new("demo", "0.2.0");
    target.previous_version = Some("0.1.0");
    target.tag = Some("v0.2.0");
    target.commit = Some("deadbeef");

    let changed = run_step(
        repo.path(),
        "version-file",
        &step,
        plan.path(),
        Some(&target),
        WritePolicy::Enforced,
    )
    .expect("step succeeds");
    assert_eq!(changed, vec!["src/version.rs".to_owned()]);
    assert_eq!(
        fs::read_to_string(repo.path().join("src/version.rs")).expect("read version.rs"),
        "demo|0.2.0|0.1.0|v0.2.0|deadbeef\n"
    );
}

#[test]
fn run_level_step_receives_only_plan_env() {
    let repo = init_repo();
    let plan = sample_plan();
    let script = format!(
        r#"test -f "${PLAN_ENV}" && test -z "${{{PACKAGE_ENV}:-}}" && test -z "${{{VERSION_ENV}:-}}" && test -z "${{{PREVIOUS_VERSION_ENV}:-}}" && test -z "${{{TAG_ENV}:-}}" && test -z "${{{RELEASE_COMMIT_ENV}:-}}""#
    );
    let step = sh_step(&script, &[], None);
    let changed = run_step(
        repo.path(),
        "smoke",
        &step,
        plan.path(),
        None,
        WritePolicy::Enforced,
    )
    .expect("run-level step succeeds");
    assert_eq!(changed, Vec::<String>::new());
}

#[test]
fn step_writing_undeclared_file_fails_naming_file_and_step() {
    let repo = init_repo();
    let plan = sample_plan();
    let script = indoc! {r#"
        echo 'pub const V: &str = "0.2.0";' > src/version.rs
        echo 'extra' >> README.md
    "#};
    let step = sh_step(script, &["src/version.rs"], None);
    let error = run_step(
        repo.path(),
        "version-file",
        &step,
        plan.path(),
        None,
        WritePolicy::Enforced,
    )
    .expect_err("undeclared write must fail");
    let text = format!("{error:#}");
    assert!(text.contains("README.md"), "expected file name in: {text}");
    assert!(
        text.contains("version-file"),
        "expected step name in: {text}"
    );
}

#[test]
fn released_step_skips_when_check_exits_zero() {
    let repo = init_repo();
    let plan = sample_plan();
    let marker = repo.path().join("announced");
    let script = format!("echo ran > {}", marker.display());
    let step = sh_step(&script, &[], Some(&["sh", "-c", "exit 0"]));

    let outcome = run_released_step(repo.path(), "announce", &step, plan.path(), None)
        .expect("released step check");
    assert_eq!(outcome, StepOutcome::Already);
    assert!(!marker.exists(), "step must not run when check exits zero");
}

#[test]
fn released_step_runs_when_check_exits_nonzero() {
    let repo = init_repo();
    let plan = sample_plan();
    let marker = repo.path().join("announced");
    let script = format!("echo ran > {}", marker.display());
    let step = sh_step(&script, &[], Some(&["sh", "-c", "exit 1"]));

    let outcome = run_released_step(repo.path(), "announce", &step, plan.path(), None)
        .expect("released step runs");
    assert_eq!(outcome, StepOutcome::Ran);
    assert!(marker.is_file(), "step must run when check exits non-zero");
}

#[test]
fn enforced_step_refuses_non_git_root() {
    let plain_dir = TempDir::new().expect("tempdir");
    let plan = sample_plan();
    let step = sh_step("true", &[], None);
    let error = run_step(
        plain_dir.path(),
        "smoke",
        &step,
        plan.path(),
        None,
        WritePolicy::Enforced,
    )
    .expect_err("non-git root must fail closed");
    let text = format!("{error:#}");
    assert!(text.contains("git repository"), "{text}");
    assert!(text.contains("smoke"), "{text}");
}
