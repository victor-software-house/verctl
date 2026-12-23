//! Core domain models, configuration schema, manifest drivers, fragments,
//! changelogs, and version bumping for `verctl`.
//!
//! This crate has no git, GitHub, HTTP, or CLI dependencies.

/// The `.config/ver.toml` schema.
pub mod config;
/// Reading and writing a version in a manifest.
pub mod driver;
mod rules;
mod runtime;
mod versioning;
mod workspace;

pub use rules::{asset_rules, ci, macos_rules, publisher_spec, runners};
pub use runtime::{
    env, hex_lower, http_date, lookup, process, read_optional, registry_token, repo, stop,
};
pub use versioning::{bump, changelog, dependents, fragment, pins};
pub use workspace::{cooldown, detect, graph, lockfile, members, opt_out};
