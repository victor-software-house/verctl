//! Release planning, gating, publishing, bootstrap, trust checks, assets,
//! packslip signing, served templates, and semver checks for `verctl`.

/// Asset target planning, tarball packing, and vendored assets.
pub mod assets;
/// First-publish bootstrap (`release --new` followed by `release trust`).
pub mod bootstrap;
/// Version PR replay content verification.
pub mod content;
/// Shared rows and crate selection for `release trust` and `release bootstrap`.
pub mod first_publish;
/// Git + GitHub glue (`repo`, `base_branch`, `load_config`).
pub mod forge;
/// Release gate and default-branch enforcement level.
pub mod gate;
/// Packslip release manifest assembly and signing.
pub mod packslip;
/// Incomplete releases owed by HEAD.
pub mod pending;
/// Version bump planning and follow-up step execution.
pub mod prepare;
/// Draft Release creation, asset uploads, registry publishing, and tagging.
pub mod publish;
/// Package publish resolution and workspace member ordering.
pub mod publisher;
/// Pull request changelog and publish opt-out guard rules.
pub mod pull_request;
mod rate_limit;
/// `check registry` proofs and release proof aggregation.
pub mod registry_check;
/// Changelog writing and Version PR opening or updating.
pub mod release;
/// `cargo-semver-checks` runner for 0.x patch releases.
pub mod semver_check;
/// Served-file template rendering and drift detection.
pub mod templates;
/// `release trust` trusted publisher registration.
pub mod trust;
/// `check trust` trusted publisher verification.
pub mod trust_check;
/// Manifest version comparison against the default branch.
pub mod versions;

/// Whether a release command applies writes or only previews them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Writes {
    /// Perform every read and write.
    #[default]
    Apply,
    /// Perform every read and write nothing.
    DryRun,
}

impl Writes {
    /// Whether this run only previews writes.
    #[must_use]
    pub const fn is_dry_run(self) -> bool {
        matches!(self, Self::DryRun)
    }
}

#[cfg(test)]
pub(crate) use verctl_test_support as test_git;
