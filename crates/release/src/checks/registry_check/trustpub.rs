//! Trusted-publishing evidence and `trustpub_only` state for `check registry`
//! and `check trust`.

use serde::Serialize;
use verctl_registry::{PublishAccess, TrustedUpload};

use crate::first_publish::TrustpubPolicy;

/// Whether a crate on crates.io enforces trusted-publishing-only uploads
/// (`trustpub_only = true`), evaluated against `.config/ver.toml`.
///
/// Not `#[non_exhaustive]`: the binary labels every state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrustpubOnly {
    /// crates.io reports `trustpub_only = true`.
    Enforced,
    /// crates.io reports `trustpub_only = false`, and `.config/ver.toml`
    /// requires it (`trusted_publishing_only: true`, the default): fails the
    /// check.
    Unprotected,
    /// crates.io reports `trustpub_only = false`, and `.config/ver.toml` opts
    /// out (`trusted_publishing_only: false`).
    Allowed,
}

impl TrustpubOnly {
    /// Classify crates.io's `trustpub_only` access mode against
    /// `.config/ver.toml`.
    #[must_use]
    pub const fn classify(access: PublishAccess, policy: TrustpubPolicy) -> Self {
        match (access, policy) {
            (PublishAccess::TrustedOnly, TrustpubPolicy::Enforce | TrustpubPolicy::Skip) => {
                Self::Enforced
            }
            (PublishAccess::AllowTokens, TrustpubPolicy::Enforce) => Self::Unprotected,
            (PublishAccess::AllowTokens, TrustpubPolicy::Skip) => Self::Allowed,
        }
    }
}

/// The failure message when a published crate still allows API-token publishes
/// while `trusted_publishing_only` is enabled.
#[must_use]
pub(crate) fn trustpub_only_fix(name: &str) -> String {
    format!(
        "{name}: accepts API-token publishes on crates.io (`trustpub_only` is false); run `verctl release trust {name}` to require trusted publishing only, or set `trusted_publishing_only = false` in .config/ver.toml"
    )
}

/// How a crate's newest version reached crates.io, against the repository
/// the check runs in. It never fails the check.
///
/// Not `#[non_exhaustive]`, for the reason [`super::State`] gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "via", rename_all = "kebab-case")]
pub enum Evidence {
    /// Trusted publishing from this repository.
    ThisRepository {
        /// The `owner/name` crates.io recorded.
        repository: String,
    },
    /// Trusted publishing from another GitHub repository.
    OtherRepository {
        /// The `owner/name` crates.io recorded.
        repository: String,
    },
    /// Trusted publishing from a GitLab project.
    #[serde(rename = "gitlab")]
    GitLab {
        /// The project path crates.io recorded.
        project_path: String,
    },
    /// Not through trusted publishing.
    Untrusted,
}

impl Evidence {
    /// `upload` against `slug`, compared without case as GitHub compares
    /// names.
    pub(crate) fn of(upload: TrustedUpload, slug: &str) -> Self {
        match upload {
            TrustedUpload::GitHub { repository } if repository.eq_ignore_ascii_case(slug) => {
                Self::ThisRepository { repository }
            }
            TrustedUpload::GitHub { repository } => Self::OtherRepository { repository },
            TrustedUpload::GitLab { project_path } => Self::GitLab { project_path },
            TrustedUpload::Untrusted => Self::Untrusted,
        }
    }

    /// The evidence in a few words: `trusted from <repository>`, `gitlab`,
    /// or `not trusted`.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::ThisRepository { repository } | Self::OtherRepository { repository } => {
                format!("trusted from {repository}")
            }
            Self::GitLab { project_path: _ } => "gitlab".to_owned(),
            Self::Untrusted => "not trusted".to_owned(),
        }
    }
}
