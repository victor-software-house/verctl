use indoc::indoc;
use rstest::rstest;

use crate::common;
use crate::common::{SnapshotScope, Suite, demo_root};

#[test]
fn status_lists_mixed_packages() {
    let suite = Suite::new("status-mixed-packages");
    let root = suite.scenario("mixed");
    common::write_demo_package(&root);
    root.file(
        ".changeset/restore.md",
        indoc! {r#"
            ---
            forkctl: patch
            "@scope/pkg": minor
            ---

            Restore.
        "#},
    );
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .current_dir(root.path())
        .env("COLUMNS", "120")
        .args(["status", "--format", "pretty", "--color", "never", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        indoc! {"
            ┌────────────┬────────────┬───────┐
            │ file       ┆ package    ┆ bump  │
            ╞════════════╪════════════╪═══════╡
            │ restore.md ┆ @scope/pkg ┆ minor │
            │ restore.md ┆ forkctl    ┆ patch │
            └────────────┴────────────┴───────┘

                pending  1
                    max  minor
                 assets  none
             unreleased  not checked (no GITHUB_TOKEN or GH_TOKEN)
            enforcement  unknown (no GITHUB_TOKEN or GH_TOKEN)
        "}
    );
}

#[test]
fn status_json_uses_the_same_report_without_ansi() {
    let suite = Suite::new("status-json-no-ansi");
    let root = suite.scenario("json");
    common::write_demo_package(&root);
    let _ = common::write_fragment(&root, "change.md", "demo", "patch", "Patch.");
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--format", "json", "--color", "always", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(output.status.success());
    assert_eq!(output.stderr, Vec::<u8>::new());
    assert!(!output.stdout.contains(&0x1b));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(value["pending"], 1);
    assert_eq!(value["max"], "patch");
    assert_eq!(value["fragments"][0]["packages"][0]["name"], "demo");
    assert!(value["unreleased"].is_null(), "{value}");
    assert_eq!(value["unreleased_unchecked"], "no GITHUB_TOKEN or GH_TOKEN");
}

#[test]
fn quiet_suppresses_only_successful_pretty_status() {
    let suite = Suite::new("status-quiet-suppresses");
    let root = suite.scenario("quiet");
    common::write_demo_package(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--quiet", "-d"])
        .arg(root.path().join("missing"))
        .output()
        .expect("spawn");
    assert!(output.status.success());
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());
}

#[test]
fn json_errors_use_stderr_and_one_envelope() {
    let suite = Suite::new("status-json-errors");
    let root = suite.scenario("bad");
    root.file(".changeset/bad.md", "nope");
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .args(["check", "--format", "json", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(!output.status.success());
    assert_eq!(output.stdout, Vec::<u8>::new());
    let value: serde_json::Value = serde_json::from_slice(&output.stderr).expect("JSON");
    assert_eq!(value["status"], "err");
    assert_eq!(value["error"]["bin"], "ver");
}

/// Agent shells force colour through `CLICOLOR_FORCE`, `FORCE_COLOR`, and
/// `COLORTERM`. JSON output, a JSON error, and a parse error under
/// `--format json` stay plain whatever those variables set, so `jq` never
/// sees an escape byte.
#[rstest]
#[case::status_ok("status-ok", &["status", "--format", "json"], Some("good"))]
#[case::check_err("check-err", &["check", "--format", "json"], Some("bad"))]
#[case::unknown_flag("unknown-flag", &["bump", "--bogus", "--format", "json"], None)]
#[case::unknown_check("unknown-check", &["--format", "json", "check", "nosuchcheck"], None)]
#[case::unknown_verb("unknown-verb", &["--format=json", "nosuchverb"], None)]
fn json_output_holds_no_escape_byte_under_forced_colour(
    #[case] label: &str,
    #[case] args: &[&str],
    #[case] dir: Option<&str>,
) {
    let suite = Suite::new(&format!("status-json-forced-colour-{label}"));
    let root = suite.scenario("colour");
    common::write_demo_package(&root);
    let _ = root.dir("good");
    let _ = root.dir("bad");
    root.file("bad/bad.md", "nope");
    let mut command = common::verctl();
    command
        .current_dir(root.path())
        .args(args)
        .env("CLICOLOR_FORCE", "1")
        .env("FORCE_COLOR", "3")
        .env("COLORTERM", "truecolor")
        .env_remove("NO_COLOR");
    if let Some(sub) = dir {
        command.arg("-d").arg(root.path().join(sub));
    }
    let output = command.output().expect("spawn");
    assert!(
        !output.stdout.contains(&0x1b) && !output.stderr.contains(&0x1b),
        "{args:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json = if output.status.success() { &output.stdout } else { &output.stderr };
    serde_json::from_slice::<serde_json::Value>(json)
        .unwrap_or_else(|error| panic!("{args:?}: not JSON: {error}"));
}

#[test]
fn skill_stub_topics_and_describe_work() {
    let stub = common::verctl()
        .args(["skill", "--stub"])
        .output()
        .expect("spawn");
    assert!(
        stub.status.success(),
        "{}",
        String::from_utf8_lossy(&stub.stderr)
    );
    assert_eq!(stub.stderr, Vec::<u8>::new());
    let stub_text = String::from_utf8(stub.stdout).expect("utf-8");
    let frontmatter: Vec<&str> = stub_text
        .lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .collect();
    assert_eq!(stub_text.lines().next(), Some("---"), "{stub_text}");
    assert_eq!(
        frontmatter.first().copied(),
        Some("name: verctl"),
        "{stub_text}"
    );
    assert!(
        frontmatter
            .iter()
            .all(|line| !line.starts_with("version:") && !line.starts_with("stub-version:")),
        "stub frontmatter must omit version keys: {stub_text}"
    );

    let tier2 = common::verctl().arg("skill").output().expect("spawn");
    assert!(
        tier2.status.success(),
        "{}",
        String::from_utf8_lossy(&tier2.stderr)
    );
    let tier2_text = String::from_utf8(tier2.stdout).expect("utf-8");
    assert_eq!(tier2_text.lines().next(), Some("# verctl"), "{tier2_text}");

    let topic = common::verctl()
        .args(["skill", "config"])
        .output()
        .expect("spawn");
    assert!(
        topic.status.success(),
        "{}",
        String::from_utf8_lossy(&topic.stderr)
    );
    let topic_text = String::from_utf8(topic.stdout).expect("utf-8");
    assert_eq!(
        topic_text.lines().next(),
        Some("# ver skill: config"),
        "{topic_text}"
    );

    let describe = common::verctl()
        .args(["describe", "--json"])
        .output()
        .expect("spawn");
    assert!(
        describe.status.success(),
        "{}",
        String::from_utf8_lossy(&describe.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&describe.stdout).expect("JSON");
    assert_eq!(value["name"], "ver");
}

#[test]
fn check_fails_closed_on_bad_fragment() {
    let suite = Suite::new("status-check-bad-fragment");
    let root = suite.scenario("bad");
    root.file(
        ".changeset/bad.md",
        indoc! {"
            nope
        "},
    );
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .current_dir(common::repo_root())
        .args(["check", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(!output.status.success());
    let _guard = SnapshotScope::new().path(&dir, "<dir>").bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"ver: <dir>/bad.md changeset must start with ---");
}

/// On GitHub Actions a failure adds one `::error` annotation after its text.
/// A JSON failure stays one envelope, so a workflow step can still parse it.
#[test]
fn a_failure_on_actions_is_annotated_unless_json() {
    let suite = Suite::new("status-actions-annotation");
    let root = suite.scenario("bad");
    root.file(".changeset/bad.md", "nope");
    let dir = root.path().join(".changeset");
    let check = |format: &[&str]| {
        common::verctl()
            .current_dir(common::repo_root())
            .env("GITHUB_ACTIONS", "true")
            .args(["check", "-d"])
            .arg(&dir)
            .args(format)
            .output()
            .expect("spawn")
    };

    let plain = check(&[]);
    assert_eq!(plain.status.code(), Some(1));
    assert_eq!(plain.stdout, Vec::<u8>::new());
    let _guard = SnapshotScope::new().path(&dir, "<dir>").bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&plain.stderr), @"
    ver: <dir>/bad.md changeset must start with ---
    ::error title=ver::<dir>/bad.md changeset must start with ---
    ");

    let json = check(&["--format", "json"]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(json.stdout, Vec::<u8>::new());
    let value: serde_json::Value = serde_json::from_slice(&json.stderr).expect("JSON");
    assert_eq!(value["status"], "err");
}

#[test]
fn prepare_cli_writes_cargo() {
    let suite = Suite::new("status-version-writes-cargo");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cargo = root.read("Cargo.toml");
    assert!(cargo.contains(r#"version = "1.0.1""#), "{cargo}");
}

#[test]
fn prepare_dry_run_writes_nothing() {
    let suite = Suite::new("status-version-dry-run");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .env("COLUMNS", "120")
        .args(["bump", "-n", "--format", "pretty", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        indoc! {"
            ┌──────┬───────┬───────┬───────┐
            │ name ┆ from  ┆ to    ┆ bump  │
            ╞══════╪═══════╪═══════╪═══════╡
            │ demo ┆ 1.0.0 ┆ 1.0.1 ┆ patch │
            └──────┴───────┴───────┴───────┘

            ## demo 1.0.1 - 2026-12-05

            - Patch.

            dry-run  nothing written
        "}
    );
    let cargo = root.read("Cargo.toml");
    assert!(cargo.contains(r#"version = "1.0.0""#), "{cargo}");
    assert!(root.path().join(".changeset/bump.md").exists());
    assert!(!root.path().join("CHANGELOG.md").exists());
}

#[test]
fn prepare_no_pr_still_writes() {
    let suite = Suite::new("status-version-no-pr");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--no-pr"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cargo = root.read("Cargo.toml");
    assert!(cargo.contains(r#"version = "1.0.1""#), "{cargo}");
}

#[test]
fn prepare_pr_noops_without_fragments() {
    let suite = Suite::new("status-version-pr-noops");
    let root = suite.scenario("noops");
    common::write_demo_package(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args(["bump", "--pr", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stdout), @"no-op	no version-changing fragments");
}

#[test]
fn prepare_pr_fails_closed_without_github_auth() {
    let suite = Suite::new("status-version-pr-no-auth");
    let root = demo_root(&suite);
    let output = common::verctl()
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .current_dir(root.path())
        .args(["bump", "--pr"])
        .output()
        .expect("spawn");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("GITHUB_TOKEN"), "{stderr}");
}
