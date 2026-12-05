//! The `completion` verb from ctl-core and the `COMPLETE` request a shell
//! sends at each TAB.

use std::process::Output;

use rstest::rstest;

use crate::common::{self, SnapshotScope, stderr, stdout};

fn run(args: &[&str], vars: &[(&str, &str)]) -> Output {
    common::verctl()
        .args(args)
        .envs(vars.iter().copied())
        .output()
        .unwrap_or_else(|error| panic!("spawn verctl: {error}"))
}

#[rstest]
#[case::bash("bash")]
#[case::zsh("zsh")]
#[case::fish("fish")]
#[case::powershell("powershell")]
#[case::elvish("elvish")]
fn each_shell_registers_ver_through_complete(#[case] shell: &str) {
    let output = run(&["completion", shell], &[]);
    assert!(output.status.success(), "{shell}: {}", stderr(&output));
    let _guard = SnapshotScope::new()
        .literal(env!("CARGO_BIN_EXE_ver"), "ver")
        .suffix(shell)
        .description(format!("`ver completion {shell}` registration script"))
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("completion", stdout(&output));
}

#[test]
fn pwsh_emits_the_same_script_as_powershell() {
    let powershell = run(&["completion", "powershell"], &[]);
    let pwsh = run(&["completion", "pwsh"], &[]);
    assert!(powershell.status.success(), "{}", stderr(&powershell));
    assert!(pwsh.status.success(), "{}", stderr(&pwsh));
    assert_eq!(stdout(&pwsh), stdout(&powershell));
}

#[test]
fn complete_offers_status_for_a_prefix() {
    let output = run(
        &["--", "ver", "st"],
        &[("COMPLETE", "bash"), ("_CLAP_COMPLETE_INDEX", "1")],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let candidates = stdout(&output);
    assert!(
        candidates.lines().any(|line| line == "status"),
        "{candidates}"
    );
}
