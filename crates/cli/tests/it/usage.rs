//! The hidden `--usage-spec` flag and the outside-`mise` environment notice.

use std::env;
use std::path::Path;
use std::process::{Command, Output};

use indoc::formatdoc;
use verctl::env::{MISE_ENV_MARKERS, OUTSIDE_MISE_NOTICE};

use crate::common::{self, Suite};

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

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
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
#[test]
fn usage_spec_lists_no_renamed_verb() {
    let output = ver(&["--usage-spec=ver"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let spec = stdout(&output);
    for removed in ["prepare", "pin", "publish", "assets"] {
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
}

#[test]
fn version_outside_mise_emits_one_ansi_free_json_notice_and_honors_suppression() {
    let suite = Suite::new("usage-outside-mise");
    let root = common::demo_root(&suite);
    let out = ver_outside_mise(root.path(), &["version", "--dry-run", "--format", "json"])
        .env("CLICOLOR_FORCE", "1")
        .env("FORCE_COLOR", "3")
        .output()
        .expect("spawn ver");
    assert!(out.status.success(), "{}", stderr(&out));
    let raw = stdout(&out);
    assert!(!raw.contains('\x1b'), "JSON must never contain ANSI: {raw}");
    let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
    assert_eq!(parsed["notices"], serde_json::json!([OUTSIDE_MISE_NOTICE]));

    let suppressed_flag = ver_outside_mise(
        root.path(),
        &[
            "--no-mise-notice",
            "version",
            "--dry-run",
            "--format",
            "json",
        ],
    )
    .output()
    .expect("spawn ver");
    assert!(
        suppressed_flag.status.success(),
        "{}",
        stderr(&suppressed_flag)
    );
    let parsed_flag: serde_json::Value =
        serde_json::from_str(&stdout(&suppressed_flag)).expect("valid JSON");
    assert!(parsed_flag.get("notices").is_none(), "{parsed_flag}");

    for truthy in ["true", "1"] {
        let suppressed_env =
            ver_outside_mise(root.path(), &["version", "--dry-run", "--format", "json"])
                .env("VERCTL_NO_MISE_NOTICE", truthy)
                .output()
                .expect("spawn ver");
        assert!(
            suppressed_env.status.success(),
            "VERCTL_NO_MISE_NOTICE={truthy}: {}",
            stderr(&suppressed_env)
        );
        let parsed_env: serde_json::Value =
            serde_json::from_str(&stdout(&suppressed_env)).expect("valid JSON");
        assert!(
            parsed_env.get("notices").is_none(),
            "VERCTL_NO_MISE_NOTICE={truthy}: {parsed_env}"
        );
    }

    let inside = ver_outside_mise(root.path(), &["version", "--dry-run", "--format", "json"])
        .env("MISE_TASK_NAME", "release")
        .output()
        .expect("spawn ver");
    assert!(inside.status.success(), "{}", stderr(&inside));
    let parsed_inside: serde_json::Value =
        serde_json::from_str(&stdout(&inside)).expect("valid JSON");
    assert!(parsed_inside.get("notices").is_none(), "{parsed_inside}");
}
