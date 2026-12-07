/// First-publish bootstrap (`release --new` followed by `release trust`).
pub mod bootstrap;
/// Shared rows and crate selection for `release trust` and `release bootstrap`.
pub mod first_publish;
/// Brownfield repository inspection, reconciliation, and onboarding for `ver
/// init`.
pub mod init;
/// Interactive npm bootstrap and OIDC trusted-publisher registration.
pub(crate) mod npm;
/// `release trust` trusted publisher registration.
pub mod trust;
