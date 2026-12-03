/// First-publish bootstrap (`release --new` followed by `release trust`).
pub mod bootstrap;
/// Shared rows and crate selection for `release trust` and `release bootstrap`.
pub mod first_publish;
/// `release trust` trusted publisher registration.
pub mod trust;
