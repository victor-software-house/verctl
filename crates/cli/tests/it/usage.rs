//! The hidden `--usage-spec` flag and the outside-`mise` environment notice.

use std::env;
use std::path::Path;
use std::process::{Command, Output};

use indoc::formatdoc;
use rstest::rstest;
use verctl::env::{MISE_ENV_MARKERS, OUTSIDE_MISE_NOTICE};

use crate::common::{self, Suite, stderr, stdout};

fn ver(args: &[&str]) -> Output {
    common::verctl()
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("spawn ver: {error}"))
}

fn ver_outside_mise(root: &Path, args: &[&str]) -> Command {
    let mut cmd = common::verctl();
    for (key, _) in env::vars_os() {
        if let Some(name) = key.to_str()
            && (name.starts_with("MISE_")
                || name.starts_with("__MISE_")
                || MISE_ENV_MARKERS.contains(&name))
        {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(root).args(args);
    cmd
}

#[test]
fn usage_spec_is_the_ver_grammar() {
    let output = ver(&["--usage-spec=ver"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let spec = stdout(&output);
    assert!(spec.lines().any(|line| line == "name ver"), "{spec}");
    assert!(spec.lines().any(|line| line == "bin ver"), "{spec}");
}

#[test]
fn usage_spec_bare_defaults_to_ver() {
    let output = ver(&["--usage-spec"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), stdout(&ver(&["--usage-spec=ver"])));
}

/// The usage spec lists none of the verbs 0.8.0 renamed, so neither help nor
/// completion offers them.
#[rstest]
#[case::prepare("prepare")]
#[case::pin("pin")]
#[case::publish("publish")]
#[case::assets("assets")]
fn usage_spec_lists_no_renamed_verb(#[case] removed: &str) {
    let output = ver(&["--usage-spec=ver"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let spec = stdout(&output);
    assert!(
        !spec
            .lines()
            .any(|line| line.trim_start().starts_with(&format!("cmd {removed} "))),
        "{}",
        formatdoc! {"
            cmd {removed}:
            {spec}
        "}
    );
}

#[test]
fn version_outside_mise_emits_one_ansi_free_json_notice() {
    let suite = Suite::new("usage-outside-mise");
    let root = common::demo_root(&suite);
    let out = ver_outside_mise(root.path(), &["bump", "--dry-run", "--format", "json"])
        .env("CLICOLOR_FORCE", "1")
        .env("FORCE_COLOR", "3")
        .output()
        .expect("spawn ver");
    assert!(out.status.success(), "{}", stderr(&out));
    let raw = stdout(&out);
    assert!(!raw.contains('\x1b'), "JSON must never contain ANSI: {raw}");
    let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
    assert_eq!(parsed["notices"], serde_json::json!([OUTSIDE_MISE_NOTICE]));
}

#[rstest]
#[case::no_mise_notice_flag(
    "flag",
    &["--no-mise-notice", "bump", "--dry-run", "--format", "json"],
    None
)]
#[case::env_true(
    "env-true",
    &["bump", "--dry-run", "--format", "json"],
    Some(("VERCTL_NO_MISE_NOTICE", "true"))
)]
#[case::env_one(
    "env-one",
    &["bump", "--dry-run", "--format", "json"],
    Some(("VERCTL_NO_MISE_NOTICE", "1"))
)]
#[case::inside_mise(
    "inside-mise",
    &["bump", "--dry-run", "--format", "json"],
    Some(("MISE_TASK_NAME", "release"))
)]
fn version_outside_mise_notice_is_suppressed(
    #[case] case_name: &str,
    #[case] args: &[&str],
    #[case] extra_env: Option<(&str, &str)>,
) {
    let suite = Suite::new(&format!("usage-outside-mise-{case_name}"));
    let root = common::demo_root(&suite);
    let mut cmd = ver_outside_mise(root.path(), args);
    if let Some((key, value)) = extra_env {
        cmd.env(key, value);
    }
    let out = cmd.output().expect("spawn ver");
    assert!(out.status.success(), "{case_name}: {}", stderr(&out));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid JSON");
    assert!(parsed.get("notices").is_none(), "{case_name}: {parsed}");
}
