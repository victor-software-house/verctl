//! Release planning, gating, publishing, bootstrap, trust checks, assets,
//! packslip signing, served templates, and semver checks for `verctl`.

/// Asset target planning, tarball packing, and vendored assets.
pub mod assets;
mod checks;
/// Git + GitHub glue (`repo`, `base_branch`, `load_config`).
pub mod forge;
/// Brownfield repository inspection, reconciliation, and onboarding for `ver
/// init`.
pub mod init;
/// Packslip release manifest assembly and signing.
pub mod packslip;
/// Incomplete releases owed by HEAD.
pub mod pending;
/// Draft Release creation, asset uploads, registry publishing, and tagging.
pub mod publish;
/// Package publish resolution and workspace member ordering.
pub mod publisher;
mod rate_limit;
mod setup;
/// Execution engine for declarative steps (`steps`, `at`, `ecosystems`).
pub mod steps;
mod versioning;

pub use checks::{
    content, gate, pull_request, registry_check, semver_check, trust_check, versions,
};
pub use setup::{bootstrap, first_publish, trust};
pub use versioning::{prepare, release, templates};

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
