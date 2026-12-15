//! How `release asset` starts every command of one target: with the
//! variables the target's `env` declares, and with its `timeout_minutes` as
//! the limit of each long build step.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use verctl_core::config::AssetTarget;
use verctl_core::process::{self, CapturedOutput};

/// The environment and build-step limit of one asset target.
///
/// Every command the target runs goes through this, so a variable such as
/// `DEVELOPER_DIR` reaches `prepare`, `build`, `xcodebuild`, `pkgbuild`,
/// `notarytool` and the verification tools alike. The process module still
/// removes every credential variable first, and the load refuses a credential
/// name in `env`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Commands {
    env: Vec<(String, String)>,
    build_timeout: Duration,
}

impl Commands {
    /// The commands of `spec`: its `env` and its `timeout_minutes`.
    pub(super) fn of(spec: &AssetTarget) -> Self {
        Self {
            env: spec
                .env
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            build_timeout: spec.timeout_minutes.duration(),
        }
    }

    /// The limit of each long step: `prepare`, `build`, each generated
    /// file's command, and the Xcode archive and export.
    pub(super) const fn build_timeout(&self) -> Duration {
        self.build_timeout
    }

    /// The declared variables as the process module takes them.
    fn pairs(&self) -> Vec<(&str, &str)> {
        self.env
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }

    /// [`process::run_inherit`] with the target's variables.
    pub(super) fn inherit(&self, argv: &[String], timeout: Duration) -> Result<()> {
        process::run_inherit_env(argv, &self.pairs(), timeout)
    }

    /// [`process::run_inherit_in`] in `dir` with the target's variables.
    pub(super) fn inherit_in(&self, argv: &[String], dir: &Path, timeout: Duration) -> Result<()> {
        process::run_inherit_in_env(argv, Some(dir), &self.pairs(), timeout)
    }

    /// [`process::run_limited`] with the target's variables.
    pub(super) fn limited(&self, argv: &[String], timeout: Duration) -> Result<String> {
        process::run_limited(argv, &self.pairs(), timeout)
    }

    /// [`process::run_captured`] with the target's variables.
    pub(super) fn captured(&self, argv: &[String], timeout: Duration) -> Result<CapturedOutput> {
        process::run_captured(argv, &self.pairs(), timeout)
    }

    /// [`process::filter`] of `stdin` with the target's variables.
    pub(super) fn filter(&self, argv: &[String], stdin: &str) -> Result<String> {
        process::filter(argv, stdin, &self.pairs())
    }
}
