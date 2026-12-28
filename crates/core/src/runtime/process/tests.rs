use std::{
    process::Command,
    time::{Duration, Instant},
};

use super::{apply_env, filter, filter_limited, run_inherit, run_limited, with_env};

#[test]
fn a_failed_command_reports_its_stderr() {
    let error = run_inherit(
        &[
            "sh".into(),
            "-c".into(),
            "echo 'crate x@0.0.1 already exists on crates.io index' >&2; exit 1".into(),
        ],
        Duration::from_secs(5),
    )
    .expect_err("failure");
    let message = format!("{error:#}");
    assert!(
        message.contains("already exists on crates.io index"),
        "{message}"
    );
}

#[test]
fn a_command_writes_its_stdout_to_stderr() {
    let error = run_inherit(
        &[
            "sh".into(),
            "-c".into(),
            "echo 'lint failed: function_missing'; exit 1".into(),
        ],
        Duration::from_secs(5),
    )
    .expect_err("failure");
    let message = format!("{error:#}");
    assert!(message.contains("function_missing"), "{message}");
}

#[test]
fn filter_returns_stdout() {
    let out = filter(&["tr".into(), "-d".into(), "\n".into()], "1.2.3\n", &[]).expect("filter");
    assert_eq!(out, "1.2.3");
}

#[test]
fn filter_times_out_and_kills() {
    let start = Instant::now();
    let error = filter_limited(
        &["sleep".into(), "30".into()],
        "",
        &[],
        Duration::from_millis(200),
        1024,
    )
    .expect_err("timeout");
    let message = format!("{error:#}");
    assert!(message.contains("timed out"), "{message}");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "kill did not return promptly: {:?}",
        start.elapsed()
    );
}

#[test]
fn run_inherit_times_out_and_kills() {
    let start = Instant::now();
    let error = run_inherit(&["sleep".into(), "30".into()], Duration::from_millis(200))
        .expect_err("timeout");
    let message = format!("{error:#}");
    assert!(message.contains("timed out"), "{message}");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "inherit timeout did not kill promptly: {:?}",
        start.elapsed()
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn wait_polling_fallback_handles_exit_timeout_and_exceeded() {
    use super::wait::{AbortSignal, WaitOutcome, wait_polling};

    let (abort, _reader) = AbortSignal::new().expect("abort signal");
    let mut fast = Command::new("true").spawn().expect("spawn true");
    assert!(matches!(
        wait_polling(&mut fast, Duration::from_secs(2), &abort).expect("poll exit"),
        WaitOutcome::Exited(status) if status.success()
    ));

    let mut slow = Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    assert!(matches!(
        wait_polling(&mut slow, Duration::from_millis(30), &abort).expect("poll timeout"),
        WaitOutcome::TimedOut
    ));
    let _ = slow.kill();
    let _ = slow.wait();

    abort.trigger_exceeded();
    let mut aborted = Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    assert!(matches!(
        wait_polling(&mut aborted, Duration::from_secs(2), &abort).expect("poll exceeded"),
        WaitOutcome::Exceeded
    ));
    let _ = aborted.kill();
    let _ = aborted.wait();
}

#[test]
fn filter_times_out_and_kills_detached_grandchild_process_group() {
    let start = Instant::now();
    let error = filter_limited(
        &["sh".into(), "-c".into(), "sleep 30 & wait".into()],
        "",
        &[],
        Duration::from_millis(200),
        1024,
    )
    .expect_err("timeout");
    let message = format!("{error:#}");
    assert!(message.contains("timed out"), "{message}");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "grandchild kept pipes open after timeout: {:?}",
        start.elapsed()
    );
}

#[test]
fn filter_rejects_oversized_stdout_without_buffering_it() {
    let start = Instant::now();
    let error = filter_limited(
        &[
            "sh".into(),
            "-c".into(),
            format!("while :; do echo {}; done", "x".repeat(64)),
        ],
        "",
        &[],
        Duration::from_secs(10),
        4096,
    )
    .expect_err("limit");
    let message = format!("{error:#}");
    assert!(message.contains("exceeded"), "{message}");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "cap waited for the firehose instead of killing: {:?}",
        start.elapsed()
    );
}

#[test]
fn filter_reports_nonzero_status() {
    let error = filter(&["false".into()], "", &[]).expect_err("fail");
    assert_eq!(
        format!("{error:#}"),
        "driver command failed: false: exit status: 1"
    );
}

#[test]
fn filter_reports_the_stderr_of_a_failed_command() {
    let error = filter(
        &["sh".into(), "-c".into(), "echo boom >&2; exit 3".into()],
        "",
        &[],
    )
    .expect_err("fail");
    assert_eq!(
        format!("{error:#}"),
        "driver command failed: sh -c echo boom >&2; exit 3: exit status: 3: boom"
    );
}

/// What a child prints for the credential variables.
/// `inherited` is set outermost, as this process's environment is, and
/// `given` is what verctl hands the child.
fn seen_by_child(inherited: &[(&str, &str)], given: &[(&str, &str)]) -> String {
    let script = r#"printf '[%s][%s][%s][%s][%s]' "$GITHUB_TOKEN" "$GH_TOKEN" "$VERCTL_REGISTRY_TOKEN" "$VERCTL_OWNER_TOKEN" "$VERCTL_PACKSLIP_KEY""#;
    let mut cmd = Command::new("sh");
    cmd.args(["-c", script]);
    for (key, value) in inherited {
        cmd.env(key, value);
    }
    apply_env(&mut cmd, given);
    let output = cmd.output().expect("run");
    String::from_utf8(output.stdout).expect("UTF-8")
}

#[test]
fn no_child_inherits_a_github_credential_a_registry_token_or_the_packslip_key() {
    let inherited = [
        ("GITHUB_TOKEN", "github"),
        ("GH_TOKEN", "gh"),
        ("VERCTL_REGISTRY_TOKEN", "registry"),
        ("VERCTL_OWNER_TOKEN", "owner"),
        ("VERCTL_PACKSLIP_KEY", "key"),
    ];
    assert_eq!(seen_by_child(&inherited, &[]), "[][][][][]");
}

/// What a child started now prints for `TOOL_HOME` and `TOOL_MODE`.
fn tool_vars() -> String {
    run_limited(
        &[
            "sh".into(),
            "-c".into(),
            r#"printf '[%s][%s]' "$TOOL_HOME" "$TOOL_MODE""#.into(),
        ],
        &[],
        Duration::from_secs(5),
    )
    .expect("run")
}

/// Every command inside `with_env` gets its variables, an inner call
/// replaces them for its span only, and nothing is left once the outer call
/// returns.
#[test]
fn with_env_sets_its_variables_on_the_commands_inside_it_only() {
    let outer = [("TOOL_HOME".to_owned(), "/opt/tool".to_owned())];
    let inner = [("TOOL_MODE".to_owned(), "fast".to_owned())];
    let seen = with_env(&outer, || {
        let nested = with_env(&inner, tool_vars);
        (tool_vars(), nested)
    });
    assert_eq!(seen, ("[/opt/tool][]".to_owned(), "[][fast]".to_owned()));
    assert_eq!(tool_vars(), "[][]");
}

/// A publisher whose `--registry-token-env` names `GITHUB_TOKEN`, as a
/// bunfig for GitHub Packages may read it, gets the registry token there
/// and nothing else.
#[test]
fn a_credential_a_command_is_given_stays_set() {
    let inherited = [("GITHUB_TOKEN", "github"), ("GH_TOKEN", "gh")];
    assert_eq!(
        seen_by_child(&inherited, &[("GITHUB_TOKEN", "given")]),
        "[given][][][][]"
    );
}
