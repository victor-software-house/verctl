//! The `completion` verb from ctl-core and the `COMPLETE` request a shell
//! sends at each TAB.

use std::process::Output;

use crate::common;

fn run(args: &[&str], vars: &[(&str, &str)]) -> Output {
    common::verctl()
        .args(args)
        .envs(vars.iter().copied())
        .output()
        .unwrap_or_else(|error| panic!("spawn verctl: {error}"))
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn each_shell_registers_verctl_through_complete() {
    for shell in ["bash", "zsh", "fish", "powershell", "pwsh", "elvish"] {
        let output = run(&["completion", shell], &[]);
        assert!(output.status.success(), "{shell}: {}", stderr(&output));
        let script = stdout(&output);
        assert!(script.contains("COMPLETE"), "{shell}: {script}");
        assert!(script.contains("verctl"), "{shell}: {script}");
    }
}

#[test]
fn complete_offers_status_for_a_prefix() {
    let output = run(
        &["--", "verctl", "st"],
        &[("COMPLETE", "bash"), ("_CLAP_COMPLETE_INDEX", "1")],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let candidates = stdout(&output);
    assert!(
        candidates.lines().any(|line| line == "status"),
        "{candidates}"
    );
}
