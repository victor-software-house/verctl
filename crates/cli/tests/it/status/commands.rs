use indoc::indoc;
use rstest::rstest;

use crate::common;
use crate::common::{SnapshotScope, Suite, demo_root};

#[test]
fn prepare_pr_preview_needs_no_auth_and_writes_nothing() {
    let suite = Suite::new("status-version-pr-preview");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_REF_NAME")
        .env_remove("GITHUB_BASE_REF")
        .args(["bump", "--pr", "--preview", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .description("`bump --pr --preview` output outside GitHub Actions")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(
        "status_version_pr_preview",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        root.read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#}
    );
    assert!(root.path().join(".changeset/bump.md").exists());
}

#[rstest]
#[case::short("short", &["-h"])]
#[case::long("long", &["--help"])]
#[case::bump_short("bump_short", &["bump", "-h"])]
fn help_has_short_and_long(#[case] name: &str, #[case] args: &[&str]) {
    let output = common::verctl().args(args).output().expect("spawn");
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .suffix(name)
        .description(format!("`ver {}` help output", args.join(" ")))
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("help", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn check_ok_when_dir_missing() {
    let suite = Suite::new("status-check-missing-dir");
    let root = suite.scenario("missing");
    let output = common::verctl()
        .current_dir(common::repo_root())
        .args(["check", "--format", "pretty", "--color", "never", "-d"])
        .arg(root.path().join("missing"))
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("fragments  ok, 0 fragment(s)"), "{stdout}");
}

/// verctl never arms a Version PR's merge: a person merges it, so the
/// removed `--auto-merge` is an unknown argument, refused before any write.
#[test]
fn prepare_refuses_auto_merge() {
    let suite = Suite::new("status-version-refuses-auto-merge");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--pr", "--auto-merge", "--color", "never"])
        .output()
        .expect("spawn");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: unexpected argument '--auto-merge' found

    Usage: ver bump --pr

    For more information, try '--help'.
    ");
    assert_eq!(
        root.read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#}
    );
    assert!(root.path().join(".changeset/bump.md").exists());
}

#[test]
fn check_refuses_what_prepare_refuses() {
    let suite = Suite::new("status-check-refuses-first-minor");
    let root = suite.scenario("refuses");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
        "#},
    );
    let check = || {
        common::verctl()
            .current_dir(root.path())
            .args(["check", "--color", "never"])
            .output()
            .expect("spawn")
    };
    let _ = common::write_fragment(&root, "first.md", "demo", "minor", "First.");
    let refused = check();
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("first_minor"), "{stderr}");
    let _ = common::write_fragment(&root, "first.md", "demo", "patch", "First.");
    let passed = check();
    assert!(
        passed.status.success(),
        "{}",
        String::from_utf8_lossy(&passed.stderr)
    );
}

/// `check` plans without writing, so a package whose `VERSION` file does not
/// exist yet passes and the file stays missing until `version` writes it.
#[test]
fn check_leaves_a_missing_version_file_missing() {
    let suite = Suite::new("status-check-missing-version");
    let root = suite.scenario("missing");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: setup
                path: actions/setup/VERSION
        "},
    );
    let _ = root.dir("actions/setup");
    let _ = common::write_fragment(&root, "first.md", "setup", "patch", "First.");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["check", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!root.path().join("actions/setup/VERSION").exists());
}

/// The verbs 0.8.0 renamed are unknown commands: each exits 2 before it
/// reads any config, with clap's unrecognized subcommand error.
#[test]
fn a_renamed_verb_is_an_unknown_command() {
    let suite = Suite::new("status-renamed-verb");
    let root = suite.scenario("renamed");
    for verb in ["prepare", "pin", "publish", "assets"] {
        let output = common::verctl()
            .current_dir(root.path())
            .args([verb, "--dry-run", "--color", "never"])
            .output()
            .expect("spawn");
        assert_eq!(output.status.code(), Some(2), "{verb}");
        assert_eq!(output.stdout, Vec::<u8>::new(), "{verb}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("unrecognized subcommand '{verb}'")),
            "{stderr}"
        );
    }
}

/// `docs` is an unknown command: verctl waits for no docs.rs build, so the
/// verb is gone with no hidden one left behind.
#[test]
fn docs_is_an_unknown_command() {
    let suite = Suite::new("status-docs-unknown");
    let root = suite.scenario("docs");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["docs", "--color", "never"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unrecognized subcommand 'docs'"),
        "{stderr}"
    );
}

/// `release --plan` is an unknown flag, and under `--format json` the
/// failure is the JSON error on stderr.
#[test]
fn release_plan_is_an_unknown_flag_in_json() {
    let suite = Suite::new("status-release-plan-unknown");
    let root = suite.scenario("plan");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["--format", "json", "release", "--plan"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    let value: serde_json::Value = serde_json::from_slice(&output.stderr).expect("JSON");
    assert_eq!(value["status"], "err");
    let message = value["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("unexpected argument '--plan'"),
        "{message}"
    );
}

/// `check --versions` is an unknown flag: `check versions` replaced it.
#[test]
fn check_versions_flag_is_an_unknown_argument() {
    let suite = Suite::new("status-check-versions-unknown");
    let root = suite.scenario("versions");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["check", "--versions", "--color", "never"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unexpected argument '--versions'"),
        "{stderr}"
    );
}

/// An unknown check exits 2 and lists the known ones.
#[test]
fn an_unknown_check_exits_2_listing_the_checks() {
    let suite = Suite::new("status-unknown-check");
    let root = suite.scenario("check");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["check", "release", "--color", "never"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[possible values: fragments, served, versions, registry, trust]"),
        "{stderr}"
    );
}

#[test]
fn help_leaves_out_the_removed_verbs() {
    let plain = common::verctl().args(["--help"]).output().expect("spawn");
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let no_color = common::verctl()
        .args(["--help", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        no_color.status.success(),
        "{}",
        String::from_utf8_lossy(&no_color.stderr)
    );
    assert!(!no_color.stdout.contains(&0x1b), "unexpected ANSI escape");
    assert_eq!(no_color.stdout, plain.stdout);
    let text = String::from_utf8_lossy(&no_color.stdout);
    let listed_commands: Vec<&str> = text
        .lines()
        .skip_while(|line| *line != "Commands")
        .skip(2)
        .take_while(|line| {
            !line.starts_with('╰') && !line.starts_with('└') && !line.trim().is_empty()
        })
        .filter(|line| line.starts_with('│'))
        .filter_map(|line| line.split('┆').next())
        .map(|cell| cell.trim_start_matches('│').trim())
        .filter(|name| !name.is_empty())
        .collect();
    assert!(
        !listed_commands.is_empty(),
        "Commands table missing: {text}"
    );
    for removed in ["prepare", "pin", "publish", "assets"] {
        assert!(
            !listed_commands.contains(&removed),
            "removed verb `{removed}` listed in Commands: {listed_commands:?}"
        );
    }
}

/// The version report lists follow-up commands under `after`; 0.7 called
/// the field `next`.
#[test]
fn version_json_lists_follow_up_commands_under_after() {
    let suite = Suite::new("status-version-after");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--dry-run", "--format", "json"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(value["after"].is_array(), "{value}");
    assert!(value.get("next").is_none(), "{value}");
}
