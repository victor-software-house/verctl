//! Shared declarative fixture and git repository helpers for workspace unit and
//! integration tests.

use std::path::{Path, PathBuf};
use std::process::Command;

pub use ctl_fixture::{BuiltRepo, GitScenario, Root, Suite, TestRepo};
use indoc::{formatdoc, indoc};

/// Default YAML configuration file path written by [`write_config`].
pub const TEST_CONFIG_FILE: &str = ".config/ver.yaml";

/// Write a repository's YAML declarations to [`TEST_CONFIG_FILE`] inside
/// `root` and return the written path.
#[must_use]
#[track_caller]
pub fn write_config(root: &Root<'_>, yaml: &str) -> PathBuf {
    root.file(TEST_CONFIG_FILE, yaml)
}

/// Format a changeset fragment bumping `package` by `bump` with `summary`.
#[must_use]
pub fn fragment(package: &str, bump: &str, summary: &str) -> String {
    formatdoc! {"
        ---
        {package}: {bump}
        ---

        {summary}
    "}
}

/// Write a changeset fragment under `.changeset/<file_name>` inside `root` and
/// return the written path.
#[must_use]
#[track_caller]
pub fn write_fragment(
    root: &Root<'_>,
    file_name: &str,
    package: &str,
    bump: &str,
    summary: &str,
) -> PathBuf {
    root.file(
        format!(".changeset/{file_name}"),
        fragment(package, bump, summary),
    )
}

/// Write the standard single-package `demo` configuration and `Cargo.toml`
/// manifest into `root`, with no changeset fragment.
#[track_caller]
pub fn write_demo_package(root: &Root<'_>) {
    let _ = write_config(
        root,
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
            version = "1.0.0"
        "#},
    );
}

/// Write the standard `demo` package and a single patch fragment into `root`.
#[track_caller]
pub fn write_demo(root: &Root<'_>) {
    write_demo_package(root);
    let _ = write_fragment(root, "bump.md", "demo", "patch", "Patch.");
}

/// Run `git` with `args` in `dir`, and return its trimmed stdout. The run uses
/// a fixed identity and no user or system configuration.
///
/// # Panics
///
/// Panics if `git` fails to spawn, exits with a non-zero status, or prints
/// non-UTF-8 stdout.
#[expect(
    clippy::expect_used,
    reason = "test fixture helper panics fast if git fails to spawn or prints non-UTF-8"
)]
#[expect(
    clippy::must_use_candidate,
    reason = "callers invoke git for side effects and ignore stdout"
)]
#[track_caller]
pub fn git(dir: &Path, args: &[&str]) -> String {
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

/// Initialise `root` as a repository on `main` (if not already initialised),
/// commit its files, and wire `origin/main` to that commit so publish checks
/// see `HEAD` on the default branch.
#[expect(
    clippy::must_use_candidate,
    reason = "callers often set up origin/main for side effects and ignore the SHA"
)]
#[track_caller]
pub fn on_default_branch(root: &Root<'_>) -> String {
    if !root.path().join(".git").exists() {
        git(root.path(), &["init", "-q", "-b", "main"]);
    }
    git(root.path(), &["add", "-A"]);
    git(
        root.path(),
        &["commit", "-q", "--allow-empty", "-m", "release"],
    );
    let head = git(root.path(), &["rev-parse", "HEAD"]);
    git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    git(
        root.path(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    head
}
