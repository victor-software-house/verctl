//! Brownfield repository inspection, reconciliation, and file generation for
//! `ver init`.
//!
//! Unlike a greenfield project templater, `init` starts from an existing
//! repository: it resolves the covering git working tree root, inspects root
//! manifests and existing release tooling without modifying anything, builds a
//! validated reconciliation plan, and applies only approved changes.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Serialize, Serializer};
use verctl_core::config::Prerelease;
use verctl_core::repo::Repo;

mod inspect;
mod plan;
mod render;

pub use inspect::inspect;
pub use plan::{apply, plan};
pub use render::{
    DEFAULT_MISE_MIN_VERSION, DEFAULT_PACKSLIP_VERSION, PACKSLIP_TOOL_KEY, VERCTL_TOOL_KEY,
    render_changeset_readme, render_mise_toml, render_packslip_manifest, render_release_workflow,
    render_ver_config,
};

/// Configuration file format written under `.config/`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigFormat {
    /// `.config/ver.toml` (default).
    #[default]
    Toml,
    /// `.config/ver.yaml`.
    Yaml,
    /// `.config/ver.jsonc`.
    Jsonc,
}

impl ConfigFormat {
    /// Repository-relative path for this configuration format.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Toml => ".config/ver.toml",
            Self::Yaml => ".config/ver.yaml",
            Self::Jsonc => ".config/ver.jsonc",
        }
    }

    /// File extension name for flags and display.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Toml => "toml",
            Self::Yaml => "yaml",
            Self::Jsonc => "jsonc",
        }
    }

    /// Infer the configuration format from an existing `.config/ver.*` path.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension().and_then(OsStr::to_str) {
            Some("toml") => Some(Self::Toml),
            Some("yaml" | "yml") => Some(Self::Yaml),
            Some("jsonc" | "json") => Some(Self::Jsonc),
            Some(_) | None => None,
        }
    }
}

impl fmt::Display for ConfigFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ConfigFormat {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw {
            "toml" => Ok(Self::Toml),
            "yaml" | "yml" => Ok(Self::Yaml),
            "jsonc" | "json" => Ok(Self::Jsonc),
            other => Err(format!(
                "config format must be toml, yaml, or jsonc, not {other:?}"
            )),
        }
    }
}

/// Package ecosystem detected from a root workspace or manifest file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageEcosystem {
    /// Rust crate or Cargo workspace (`Cargo.toml`).
    Cargo,
    /// JavaScript or TypeScript package (`package.json`).
    Npm,
    /// Python project (`pyproject.toml`).
    Python,
    /// Go module (`go.mod`).
    Go,
    /// Plain `VERSION` file.
    Version,
}

impl PackageEcosystem {
    /// Short lowercase display label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Npm => "npm",
            Self::Python => "python",
            Self::Go => "go",
            Self::Version => "version",
        }
    }
}

impl fmt::Display for PackageEcosystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Built-in GitHub Actions release asset target supported directly by `verctl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum BuiltinTarget {
    /// Apple Silicon macOS (`aarch64-apple-darwin`, `xcode-27`).
    #[serde(rename = "darwin-arm64")]
    DarwinArm64,
    /// Linux `x86_64` glibc (`x86_64-unknown-linux-gnu`, `ubuntu-26.04`).
    #[serde(rename = "linux-x64")]
    LinuxX64,
    /// Linux arm64 glibc (`aarch64-unknown-linux-gnu`, `ubuntu-26.04-arm`).
    #[serde(rename = "linux-arm64")]
    LinuxArm64,
    /// Linux `x86_64` static musl (`x86_64-unknown-linux-musl`,
    /// `ubuntu-26.04`).
    #[serde(rename = "linux-x64-musl")]
    LinuxX64Musl,
    /// Linux arm64 static musl (`aarch64-unknown-linux-musl`,
    /// `ubuntu-26.04-arm`).
    #[serde(rename = "linux-arm64-musl")]
    LinuxArm64Musl,
}

impl BuiltinTarget {
    /// All built-in targets in display order.
    pub const ALL: [Self; 5] = [
        Self::DarwinArm64,
        Self::LinuxX64,
        Self::LinuxArm64,
        Self::LinuxX64Musl,
        Self::LinuxArm64Musl,
    ];

    /// Default targets suggested for binary repositories.
    pub const DEFAULT_BINARY: [Self; 3] = [Self::DarwinArm64, Self::LinuxX64, Self::LinuxArm64];

    /// Target key written under `[assets]` in `.config/ver.toml`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DarwinArm64 => "darwin-arm64",
            Self::LinuxX64 => "linux-x64",
            Self::LinuxArm64 => "linux-arm64",
            Self::LinuxX64Musl => "linux-x64-musl",
            Self::LinuxArm64Musl => "linux-arm64-musl",
        }
    }

    /// Short human hint describing platform and runner.
    #[must_use]
    pub const fn hint(self) -> &'static str {
        match self {
            Self::DarwinArm64 => "macOS arm64 (xcode-27)",
            Self::LinuxX64 => "Linux x64 glibc (ubuntu-26.04)",
            Self::LinuxArm64 => "Linux arm64 glibc (ubuntu-26.04-arm)",
            Self::LinuxX64Musl => "Linux x64 static musl (ubuntu-26.04)",
            Self::LinuxArm64Musl => "Linux arm64 static musl (ubuntu-26.04-arm)",
        }
    }
}

impl fmt::Display for BuiltinTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BuiltinTarget {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw {
            "darwin-arm64" => Ok(Self::DarwinArm64),
            "linux-x64" => Ok(Self::LinuxX64),
            "linux-arm64" => Ok(Self::LinuxArm64),
            "linux-x64-musl" => Ok(Self::LinuxX64Musl),
            "linux-arm64-musl" => Ok(Self::LinuxArm64Musl),
            other => Err(format!(
                "target must be one of darwin-arm64, linux-x64, linux-arm64, linux-x64-musl, linux-arm64-musl, not {other:?}"
            )),
        }
    }
}

/// How reconciliation handles an existing file whose contents differ from the
/// newly generated file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Leave differing existing files untouched and report `skip`.
    #[default]
    Keep,
    /// Replace differing existing files and report `overwrite`.
    Overwrite,
}

/// Whether `packslip.sigstore.json` signing is enabled for release binaries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PackslipMode {
    /// Omit `[packslip]` and `.config/packslip.toml`.
    #[default]
    Disabled,
    /// Configure `[packslip]` and `.config/packslip.toml`, and pin `packslip`
    /// in `mise.toml`.
    Enabled,
}

/// Whether a managed onboarding file is included in the reconciliation plan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileSelection {
    /// Include this file in the plan.
    #[default]
    Include,
    /// Omit this file from the plan.
    Exclude,
}

/// One internal Cargo workspace dependency pinned at an exact workspace version
/// in root `Cargo.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspacePin {
    /// Dependency key in `[workspace.dependencies]`.
    pub crate_name: String,
    /// Relative path inside the workspace.
    pub member_path: String,
}

/// One package discovered in an existing repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetectedPackage {
    /// Package name read from its manifest or directory.
    pub name: String,
    /// Repository-relative manifest path (`Cargo.toml`, `package.json`, etc.).
    pub path: String,
    /// Current version string, when present in the manifest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Detected package ecosystem.
    pub ecosystem: PackageEcosystem,
    /// Default publisher inferred from the manifest and lockfile (`cargo`,
    /// `bun`, `npm`, `pnpm`, `yarn`, or `none`).
    pub inferred_publisher: String,
    /// Default registry alias when inferred (for example `npm` or `github`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inferred_registry: Option<String>,
    /// Binary executable target names discovered for this package.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub binaries: Vec<String>,
    /// Lockfile refresh command inferred for this package, when a lockfile
    /// exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockfile_command: Option<Vec<String>>,
    /// Repository-relative lockfile path, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockfile_path: Option<String>,
    /// Workspace member names when this entry represents a unified Cargo
    /// workspace.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub workspace_members: Vec<String>,
    /// Internal Cargo workspace dependency pins found in root `Cargo.toml`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub internal_pins: Vec<WorkspacePin>,
}

/// State of `mise.toml` at the repository root.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum MiseState {
    /// No `mise.toml` exists at the repository root.
    #[default]
    Missing,
    /// `mise.toml` exists at the repository root.
    Present {
        /// Whether `[tools]` already declares
        /// `packslip:victor-software-house/verctl`.
        has_verctl: bool,
        /// Whether `[tools]` already declares `packslip`.
        has_packslip: bool,
    },
}

impl MiseState {
    /// Returns `true` when `mise.toml` exists at the repository root.
    #[must_use]
    pub const fn is_present(self) -> bool {
        matches!(
            self,
            Self::Present {
                has_verctl: _,
                has_packslip: _,
            }
        )
    }
}

/// State of `.github/workflows/release.yml` at the repository root.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowState {
    /// No `.github/workflows/release.yml` exists.
    #[default]
    Missing,
    /// `.github/workflows/release.yml` exists but does not call verctl.
    Custom,
    /// `.github/workflows/release.yml` already calls verctl's reusable
    /// workflow.
    Verctl,
}

/// Existing onboarding-relevant files detected in the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ExistingFiles {
    /// Existing `.config/ver.<ext>` path, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ver_config: Option<String>,
    /// Existing `mise.toml` state at the repository root.
    pub mise: MiseState,
    /// Existing `.github/workflows/release.yml` state.
    pub workflow: WorkflowState,
    /// Whether `.config/packslip.toml` exists.
    pub has_packslip_manifest: bool,
    /// Whether `.changeset/` exists.
    pub has_changeset_dir: bool,
    /// Existing competing release tools detected at the repository root.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub competing_tools: Vec<String>,
}

/// Read-only inspection summary of an existing repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoInspection {
    /// Resolved repository root (git working tree root when inside a git repo).
    pub root: PathBuf,
    /// Whether `root` is inside a git repository.
    pub is_git_repo: bool,
    /// Detected GitHub `owner/name` from `origin` or `GITHUB_REPOSITORY`, if
    /// any.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_remote"
    )]
    pub remote: Option<Repo>,
    /// Default branch inferred from `origin/HEAD` or current branch (`main`
    /// fallback).
    pub default_branch: String,
    /// Packages discovered from root manifests in fixed provider order.
    pub packages: Vec<DetectedPackage>,
    /// Existing config, workflow, mise, and competing tool state.
    pub existing: ExistingFiles,
    /// Informational notices surfaced during inspection.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

#[expect(
    clippy::ref_option,
    reason = "serde serialize_with passes &Option<T> by reference"
)]
fn serialize_remote<S>(remote: &Option<Repo>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    remote
        .as_ref()
        .map(|repo| format!("{}/{}", repo.owner, repo.name))
        .serialize(serializer)
}

impl RepoInspection {
    /// Recommended binary name when any detected package builds a binary
    /// target.
    #[must_use]
    pub fn primary_binary(&self) -> Option<&str> {
        self.packages
            .iter()
            .find_map(|pkg| pkg.binaries.first().map(String::as_str))
    }

    /// Build recommended [`InitOptions`] directly from the inspected
    /// repository.
    #[must_use]
    pub fn recommended_options(
        &self,
        verctl_version: &str,
        workflow_ref: Option<&str>,
    ) -> InitOptions {
        let config_format = self
            .existing
            .ver_config
            .as_deref()
            .and_then(|rel| ConfigFormat::from_path(Path::new(rel)))
            .unwrap_or_default();
        let selected_packages = self.packages.iter().map(|pkg| pkg.name.clone()).collect();
        let primary_bin = self.primary_binary().map(str::to_owned);
        let targets = if primary_bin.is_some() {
            BuiltinTarget::DEFAULT_BINARY.to_vec()
        } else {
            Vec::new()
        };
        let packslip = if primary_bin.is_some() {
            PackslipMode::Enabled
        } else {
            PackslipMode::Disabled
        };
        InitOptions {
            verctl_version: verctl_version.to_owned(),
            workflow_ref: workflow_ref.map(str::to_owned),
            config_format,
            selected_packages,
            publisher_override: None,
            registry_override: None,
            owners: Vec::new(),
            prerelease: None,
            asset_bin: primary_bin,
            targets,
            packslip,
            mise: FileSelection::Include,
            workflow: FileSelection::Include,
            changeset: if self.existing.has_changeset_dir {
                FileSelection::Exclude
            } else {
                FileSelection::Include
            },
            conflict_policy: ConflictPolicy::Keep,
        }
    }
}

/// Complete resolved inputs controlling what `ver init` plans and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitOptions {
    /// Running `verctl` version pinned into `mise.toml` and workflow comments.
    pub verctl_version: String,
    /// Optional explicit commit SHA or tag ref for `release.yml` (`uses:
    /// ...@<ref>`).
    pub workflow_ref: Option<String>,
    /// Target format for `.config/ver.<ext>`.
    pub config_format: ConfigFormat,
    /// Names of detected packages to include in `.config/ver.<ext>`.
    pub selected_packages: Vec<String>,
    /// Optional explicit publisher overriding inferred per-package publishers.
    pub publisher_override: Option<String>,
    /// Optional explicit registry alias overriding inferred per-package
    /// registries.
    pub registry_override: Option<String>,
    /// Optional crates.io owner logins written to top-level `owners`.
    pub owners: Vec<String>,
    /// Optional static prerelease channel written to packages (such as `rc`).
    pub prerelease: Option<Prerelease>,
    /// Binary executable name for `[assets].bin` when targets are enabled.
    pub asset_bin: Option<String>,
    /// Selected built-in release binary targets.
    pub targets: Vec<BuiltinTarget>,
    /// Whether `[packslip]` and `.config/packslip.toml` are generated.
    pub packslip: PackslipMode,
    /// Whether `mise.toml` is created or surgically updated.
    pub mise: FileSelection,
    /// Whether `.github/workflows/release.yml` is managed.
    pub workflow: FileSelection,
    /// Whether `.changeset/README.md` is created when missing.
    pub changeset: FileSelection,
    /// Conflict handling for existing differing files.
    pub conflict_policy: ConflictPolicy,
}

/// Action planned for one repository file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileAction {
    /// File does not exist yet and will be created.
    Create,
    /// Existing file will be surgically updated (preserving unrelated content).
    Update,
    /// Existing differing file will be replaced (`--force` or confirmed
    /// overwrite).
    Overwrite,
    /// Existing file already matches desired content.
    Unchanged,
    /// Existing differing file left untouched under [`ConflictPolicy::Keep`].
    Skip,
}

impl FileAction {
    /// Lowercase status label shown in tables and JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Overwrite => "overwrite",
            Self::Unchanged => "unchanged",
            Self::Skip => "skip",
        }
    }

    /// Whether this action writes bytes to disk when applied.
    #[must_use]
    pub const fn writes_file(self) -> bool {
        matches!(self, Self::Create | Self::Update | Self::Overwrite)
    }
}

impl fmt::Display for FileAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One file entry in an [`InitPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedFile {
    /// Repository-relative path.
    pub path: String,
    /// Planned action for this path.
    pub action: FileAction,
    /// Short explanation of what will happen or why it was skipped.
    pub summary: String,
    /// Rendered target content (omitted from serialized reports).
    #[serde(skip)]
    pub contents: String,
}

/// Actionable follow-up step displayed after `ver init` completes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NextStep {
    /// Short heading for the follow-up step.
    pub title: String,
    /// Concrete command, URL, or action to take.
    pub detail: String,
}

/// Complete, validated onboarding plan ready for preview or writing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InitPlan {
    /// Resolved repository root.
    pub root: PathBuf,
    /// Every managed file and its planned action.
    pub files: Vec<PlannedFile>,
    /// Notices carried from inspection or conflict detection.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    /// Tailored next steps derived from detected packages and written files.
    pub next_steps: Vec<NextStep>,
}

/// Result of applying (or dry-running) an [`InitPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppliedInit {
    /// Repository-relative paths actually written (empty under dry-run).
    pub written: Vec<String>,
    /// Whether the apply step ran in dry-run mode.
    pub dry_run: bool,
}

#[cfg(test)]
mod tests;
