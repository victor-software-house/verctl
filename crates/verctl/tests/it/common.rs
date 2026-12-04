#![allow(
    dead_code,
    clippy::expect_used,
    reason = "each test binary uses its own subset of these fixture helpers, which fail fast"
)]

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use indoc::indoc;
use tempfile::TempDir;

/// Default YAML fixture path written by [`write_config`].
pub(crate) const TEST_CONFIG_FILE: &str = ".config/ver.yaml";

/// Write a repo's YAML declarations where verctl discovers them. Return the
/// path, so a test can pass it to `-c` or `Config::load` without spelling the
/// layout again.
pub(crate) fn write_config(root: &Path, yaml: &str) -> PathBuf {
    let path = root.join(TEST_CONFIG_FILE);
    fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    fs::write(&path, yaml).expect("cfg");
    path
}

pub(crate) fn demo_root() -> TempDir {
    let root = TempDir::new().expect("tmp");
    write_demo(root.path());
    root
}

/// The demo package's config and manifest, with no fragment.
pub(crate) fn write_demo_package(root: &Path) {
    write_config(
        root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    fs::write(
        root.join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    )
    .expect("cargo");
}

pub(crate) fn write_demo(root: &Path) {
    write_demo_package(root);
    let changes = root.join(".changeset");
    fs::create_dir_all(&changes).expect("dir");
    fs::write(
        changes.join("bump.md"),
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
    )
    .expect("frag");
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
        key.starts_with("VERCTL_") || COLOUR.contains(&key) || TOKENS.contains(&key)
    })
}

/// The verctl binary under test, with every variable that [`is_cleared`]
/// matches removed.
pub(crate) fn verctl() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_verctl"));
    for (name, _) in env::vars_os() {
        if is_cleared(&name) {
            command.env_remove(name);
        }
    }
    command
}

pub(crate) use verctl_test_support::{commit_all, git, init};

/// Commit everything in `dir` as the tip of `main`, with an `origin` whose
/// `main` is that commit, so a publish there can prove HEAD is on the
/// default branch.
pub(crate) fn on_default_branch(dir: &Path) {
    init(dir);
    let head = commit_all(dir, "release");
    git(
        dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    git(dir, &["update-ref", "refs/remotes/origin/main", &head]);
}

/// The workspace root directory (two levels above `crates/verctl`).
pub(crate) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}
