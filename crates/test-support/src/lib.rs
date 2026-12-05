//! Shared declarative fixture and git repository helpers for workspace unit and
//! integration tests.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub use ctl_fixture::{BuiltRepo, GitScenario, Root, Suite, TestRepo};
use indoc::{formatdoc, indoc};
use insta::internals::SettingsBindDropGuard;

/// Default YAML configuration file path written by [`write_config`].
pub const TEST_CONFIG_FILE: &str = ".config/ver.yaml";

/// Builder over [`insta::Settings::clone_current`] for workspace snapshot
/// assertions.
///
/// Registers literal-escaped `insta` filters (temporary directories, commit
/// SHAs, mock server URLs, package versions) and reviewer metadata
/// (`description`, `snapshot_suffix`, `omit_expression`) so tests do not chain
/// manual `.replace(...)` calls that leak into snapshot headers.
pub struct SnapshotScope {
    settings: insta::Settings,
}

impl fmt::Debug for SnapshotScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnapshotScope").finish_non_exhaustive()
    }
}

impl Default for SnapshotScope {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapshotScope {
    /// Start from the current thread's active `insta` settings.
    #[must_use]
    pub fn new() -> Self {
        Self {
            settings: insta::Settings::clone_current(),
        }
    }

    /// Replace every occurrence of `path` with `replacement`.
    #[must_use]
    pub fn path(self, path: &Path, replacement: &str) -> Self {
        let display = path.display().to_string();
        self.literal(&display, replacement)
    }

    /// Replace every literal occurrence of `value` with `replacement`.
    #[must_use]
    pub fn literal(mut self, value: &str, replacement: &str) -> Self {
        if !value.is_empty() {
            let escaped_replacement = replacement.replace('$', "$$");
            self.settings
                .add_filter(&regex::escape(value), escaped_replacement);
        }
        self
    }

    /// Set the snapshot file suffix (`<name>@<suffix>.snap`), for `rstest` or
    /// parameterized snapshot cases.
    #[must_use]
    pub fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.settings.set_snapshot_suffix(suffix);
        self
    }

    /// Attach a human-readable scenario description to the snapshot header.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.settings.set_description(description);
        self
    }

    /// Omit the stringified Rust expression from external `.snap` headers when
    /// it is only a local variable name.
    #[must_use]
    pub fn omit_expression(mut self) -> Self {
        self.settings.set_omit_expression(true);
        self
    }

    /// Run `body` with these snapshot settings active on the current thread.
    pub fn bind<F, R>(&self, body: F) -> R
    where
        F: FnOnce() -> R,
    {
        self.settings.bind(body)
    }

    /// Bind these settings until the returned guard is dropped.
    #[must_use = "assign the guard to a local variable so the snapshot settings remain active"]
    pub fn bind_to_scope(&self) -> SettingsBindDropGuard {
        self.settings.bind_to_scope()
    }
}

/// Format a minimal `Cargo.toml` manifest for `package` at `version`.
#[must_use]
pub fn cargo_manifest(package: &str, version: &str) -> String {
    formatdoc! {r#"
        [package]
        name = "{package}"
        version = "{version}"
    "#}
}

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
