//! Shared git repository fixture helpers for workspace unit and integration
//! tests.

use std::path::Path;
use std::process::Command;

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

/// Initialise a repository in `dir` with `main` as its initial branch.
pub fn init(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
}

/// Commit everything in `dir` as a child of HEAD, using `subject`, and return
/// the new commit's id. An unchanged tree still commits.
#[expect(
    clippy::must_use_candidate,
    reason = "callers often commit for side effects and ignore the returned SHA"
)]
pub fn commit_all(dir: &Path, subject: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", subject]);
    git(dir, &["rev-parse", "HEAD"])
}
