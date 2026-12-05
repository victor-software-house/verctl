#![allow(
    dead_code,
    clippy::expect_used,
    reason = "each test binary uses its own subset of these fixture helpers, which fail fast"
)]

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) use verctl_test_support::{
    Root, Suite, TEST_CONFIG_FILE, TestRepo, fragment, git, on_default_branch, write_config,
    write_demo, write_demo_package, write_fragment,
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
/// a GitHub token, or any `VERCTL_*` flag binding.
///
/// Stripping them lets the suite pass in any shell or CI job. Every flag and
/// token then comes from argv or the test, unless a test sets its variable
/// back on top. A key that is not UTF-8 is none of these.
pub(crate) fn is_cleared(key: &OsStr) -> bool {
    key.to_str().is_some_and(|key| {
        key.starts_with("VERCTL_")
            || key == "COLUMNS"
            || COLOUR.contains(&key)
            || TOKENS.contains(&key)
    })
}

/// The verctl binary under test, with every variable that [`is_cleared`]
/// matches removed.
pub(crate) fn verctl() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ver"));
    for (name, _) in env::vars_os() {
        if is_cleared(&name) {
            command.env_remove(name);
        }
    }
    command
}

/// The workspace root directory (two levels above `crates/cli`).
pub(crate) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}
