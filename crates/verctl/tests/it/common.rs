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
use verctl::config;

/// Write a repo's declarations where verctl looks for them. Return the path, so
/// a test can pass it to `-c` or `Config::load` without spelling the layout
/// again.
pub(crate) fn write_config(root: &Path, yaml: &str) -> PathBuf {
    let path = root.join(config::FILE);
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

/// Run `git` with `args` in `dir`, and return its trimmed stdout. The run uses
/// a fixed identity and no user or system configuration. A failure panics with
/// stderr.
pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("git stdout is utf-8")
        .trim()
        .to_owned()
}

/// Initialise a repository in `dir` with `main` as its initial branch.
pub(crate) fn init(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
}

/// Commit everything in `dir` as a child of HEAD, using `subject`, and return
/// the new commit's id. An unchanged tree still commits.
pub(crate) fn commit_all(dir: &Path, subject: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", subject]);
    git(dir, &["rev-parse", "HEAD"])
}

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
