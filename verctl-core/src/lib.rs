//! Core domain models, configuration schema, manifest drivers, fragments,
//! changelogs, and version bumping for `verctl`.
//!
//! This crate has no git, GitHub, HTTP, or CLI dependencies.

/// Pure asset target naming and generated-file path validation rules.
pub mod asset_rules;
/// The next version for a bump.
pub mod bump;
/// Changelog entries rendered from a release.
pub mod changelog;
/// Continuous-integration matrix planning.
pub mod ci;
/// The `.ctl/ver.yaml` schema.
pub mod config;
/// What cargo's publish-age cooldown refuses.
pub mod cooldown;
/// Lockfile ownership detection from the repository tree.
pub mod detect;
/// Reading and writing a version in a manifest.
pub mod driver;
/// Shared environment variables, event payload helpers, and `$GITHUB_OUTPUT`.
pub mod env;
/// Changeset fragments.
pub mod fragment;
/// A Go module's version on its `go.mod` module line.
pub(crate) mod gomod;
/// The IMF-fixdate a registry gives for a retry.
pub mod http_date;
/// Lockfile parsing for Version PR content checks.
pub mod lockfile;
/// Lookups outside the commit, and the error for one that could not run.
pub mod lookup;
/// A package's version on one marker line of any file.
pub(crate) mod marker;
/// Workspace member discovery via `cargo metadata --offline`.
pub mod members;
/// Whether a manifest opts its package out of publishing.
pub mod opt_out;
/// Version pins and pattern validation.
pub mod pins;
/// Running external commands with scrubbed credentials.
pub mod process;
/// Pure publisher schema, options, and resolution rules.
pub mod publisher_spec;
/// Registry and owner token parsing and environment binding.
pub mod registry_token;
/// GitHub repository slug and remote URL parsing.
pub mod repo;
/// Runner machine declarations.
pub mod runners;
/// Draft Release stop-record codec.
pub mod stop;
