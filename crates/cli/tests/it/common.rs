#![allow(
    dead_code,
    clippy::expect_used,
    reason = "each test binary uses its own subset of these fixture helpers, which fail fast"
)]

pub(crate) mod mocks;

use std::env;
use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use indoc::formatdoc;
pub(crate) use verctl_test_support::{
    Root, SnapshotScope, Suite, TEST_CONFIG_FILE, TestRepo, cargo_manifest, fragment, git,
    on_default_branch, write_config, write_demo, write_demo_package, write_fragment,
};

pub(crate) fn demo_root(suite: &Suite) -> Root<'_> {
    let root = suite.scenario("demo");
    write_demo(&root);
    root
}

const COLOUR: [&str; 5] = [
    "CLICOLOR",
    "CLICOLOR_FORCE",
    "FORCE_COLOR",
    "NO_COLOR",
    "COLORTERM",
];

/// The tokens `status` reaches GitHub with when one is set.
const TOKENS: [&str; 2] = ["GITHUB_TOKEN", "GH_TOKEN"];

/// Whether no child verctl may inherit `key`: an agent-shell colour variable,
/// a GitHub token, `COLUMNS`, `GITHUB_ACTIONS` (under which a failure also
/// writes an `::error` annotation to stderr), any `CTL_CORE_*` layout
/// default, or any `VERCTL_*` flag binding.
///
/// Stripping them lets the suite pass in any shell or CI job. Every flag and
/// token then comes from argv or the test, unless a test sets its variable
/// back on top. A key that is not UTF-8 is none of these.
pub(crate) fn is_cleared(key: &OsStr) -> bool {
    key.to_str().is_some_and(|key| {
        key.starts_with("VERCTL_")
            || key.starts_with("CTL_CORE_")
            || key == "COLUMNS"
            || key == "GITHUB_ACTIONS"
            || COLOUR.contains(&key)
            || TOKENS.contains(&key)
    })
}

/// Fixed UTC date (`2026-12-05`) passed via `SOURCE_DATE_EPOCH` so CLI
/// changelog snapshots remain deterministic across calendar days.
pub(crate) const TEST_DATE_EPOCH: &str = "1796428800";

/// The verctl binary under test, with every variable that [`is_cleared`]
/// matches removed and `SOURCE_DATE_EPOCH` pinned for deterministic dates.
pub(crate) fn verctl() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ver"));
    for (name, _) in env::vars_os() {
        if is_cleared(&name) {
            command.env_remove(name);
        }
    }
    command.env("SOURCE_DATE_EPOCH", TEST_DATE_EPOCH);
    command
}

/// [`verctl`] with no host `CI` or `GITHUB_*` variables, so each run sees only
/// the GitHub environment the test sets explicitly.
pub(crate) fn off_actions() -> Command {
    let mut command = verctl();
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|key| key == "CI" || key.starts_with("GITHUB_"))
        {
            command.env_remove(key);
        }
    }
    command
}

/// UTF-8 lossy stdout of `output`.
pub(crate) fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// UTF-8 lossy stderr of `output`.
pub(crate) fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Combined stdout and stderr of `output`, uncollapsed, for snapshot review.
pub(crate) fn raw_output(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

/// Combined stdout and stderr of `output` with every run of whitespace
/// collapsed to one space.
pub(crate) fn printed(output: &Output) -> String {
    raw_output(output)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Write an executable script (`0755`) at `rel` inside `root`.
pub(crate) fn write_exec(root: &Root<'_>, rel: &str, body: &str) -> PathBuf {
    let path = root.file(rel, body);
    fs::set_permissions(&path, Permissions::from_mode(0o755)).expect("chmod script");
    path
}

/// Write a virtual Cargo workspace at `root` whose `members` inherit `version`.
pub(crate) fn write_workspace(root: &Root<'_>, members: &[&str], version: &str) {
    let listed = members
        .iter()
        .map(|name| format!(r#""{name}""#))
        .collect::<Vec<_>>()
        .join(", ");
    root.file(
        "Cargo.toml",
        formatdoc! {r#"
            [workspace]
            resolver = "3"
            members = [{listed}]

            [workspace.package]
            version = "{version}"
            edition = "2024"
        "#},
    );
    for name in members {
        root.file(format!("{name}/src/lib.rs"), "");
        root.file(
            format!("{name}/Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version.workspace = true
                edition.workspace = true
            "#},
        );
    }
}

/// The workspace root directory (two levels above `crates/cli`).
pub(crate) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

/// Read a recorded branch-rules JSON fixture under `tests/testdata/rules/`.
pub(crate) fn rules_fixture(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/testdata/rules")
            .join(name),
    )
    .expect("read rules fixture")
}
