//! Whether a registry already lists a package version.
//!
//! `release` checks the registry before it runs a publisher, so a rerun after
//! a partial failure skips the upload. It checks again afterwards, so a
//! publisher that exits zero without publishing fails the run.
//!
//! A cargo package that the stock publisher sends to crates.io is read from
//! the crates.io sparse index. Any other package is checked through its
//! recipe's `query`, or has no check and keeps the stderr match.

use std::{
    fmt,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use anyhow::{Result, bail};
use bok::With;
use verctl_core::{lookup, process};

mod assets;
mod cargo_target;
mod http;
mod index;
/// Direct npm-compatible registry client, `bun pm pack` tarball inspector, and
/// npm OIDC trusted-publishing token exchange.
pub mod npm;
mod openapi;
/// Automated contract check against crates.io's OpenAPI 3.1 schema.
pub mod openapi_contract;
/// Shared registry protocol errors and sans-IO state machines.
pub mod protocol;
/// Direct crates.io package upload (`PUT <api>/crates/new`) via `crates-io`
/// and `reqwest`.
pub mod publish;
mod trusted;
mod trustpub_only;

pub use cargo_target::{CargoEnv, CargoTarget, cargo_member_target, cargo_target};
pub use http::tls;
pub(crate) use http::{
    QueryReply, answer, block, client_for, fetch_text, fetch_text_resilient, parse_retry_after,
    reason, refusal, sensitive, unanswered, user_agent,
};
#[cfg(test)]
use index::index_path;
pub use index::{
    IndexStatus, TrustedUpload, crates_io_baseline, crates_io_listing, crates_io_lists,
    crates_io_newest_trust, crates_io_user_owners,
};
/// Automated contract check against npm's official `OpenAPI` 3.1 YAML specs.
pub use npm::contract as npm_contract;
use npm::{
    NpmVersionLifecycle, is_github_packages_registry, npm_version_ready, npm_version_status,
};
pub use openapi::{ContractReport, ContractStatus};
#[cfg(test)]
use trusted::MAX_RETRIES;
pub use trusted::{
    CreateOutcome, GithubConfig, TrustedPublishers, crates_io_add_github_config,
    crates_io_github_configs,
};
pub(crate) use trusted::{GithubConfigsMeta, MAX_TRUSTED_PUBLISHER_PAGES};
pub use trustpub_only::{
    PublishAccess, TrustpubOnlyOutcome, crates_io_delete_github_configs_for_workflow,
    crates_io_set_trustpub_only, crates_io_trustpub_only,
};

/// The root URL of the crates.io sparse index.
///
/// The index is public and needs no auth. It is the listing Cargo itself
/// trusts for crates.io, as the [sparse protocol] documents.
///
/// [sparse protocol]: https://doc.rust-lang.org/cargo/reference/registry-index.html#sparse-protocol
pub const CRATES_IO_INDEX: &str = "https://index.crates.io";

/// The root URL of the crates.io API, which [`crates_io_user_owners`],
/// [`crates_io_newest_trust`], and [`crates_io_github_configs`] read.
pub const CRATES_IO_API: &str = "https://crates.io/api/v1";

/// The crates.io a run reads, and the owner's token its `trust` proof sends
/// there.
///
/// `release --crates-io-index` and `--crates-io-api` set the two addresses,
/// so a run can read crates.io's staging instance, or a test a recorded one.
///
/// Its `Debug` output shows whether the token is set and hides it, so an
/// error or a log line that prints it contains no secret.
#[derive(Clone, Copy, PartialEq, Eq, With)]
#[bok(const)]
pub struct CratesIo<'a> {
    /// The sparse index root, such as [`CRATES_IO_INDEX`], which the
    /// completeness check and the check after each upload read.
    pub index: &'a str,
    /// The API root, such as [`CRATES_IO_API`], which the release proof reads.
    pub api: &'a str,
    /// An owner's token for the `trust` proof, from
    /// [`verctl_core::registry_token::OWNER`], or `None` to skip it.
    pub owner_token: Option<&'a str>,
}

impl CratesIo<'static> {
    /// crates.io itself, with no owner's token.
    pub const PUBLIC: Self = Self {
        index: CRATES_IO_INDEX,
        api: CRATES_IO_API,
        owner_token: None,
    };
}

impl fmt::Debug for CratesIo<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CratesIo")
            .field("index", &self.index)
            .field("api", &self.api)
            .field("owner_token", &self.owner_token.map(|_| "<redacted>"))
            .finish()
    }
}

/// How long one `query` command may run.
const QUERY_TIMEOUT: Duration = Duration::from_mins(1);

/// How long to wait between the checks after a publish. The crates.io index
/// and npm-compatible metadata can trail a successful upload by tens of
/// seconds. One check right after the publisher exits would then fail a good
/// release.
///
/// The total stays near two minutes, short enough that a publisher which
/// exited zero without publishing still fails the job promptly.
pub const LISTING_DELAYS: [Duration; 6] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

/// How `release` decides whether a package version is already published.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Read the crate's file in the crates.io sparse index.
    CratesIo {
        /// The crate name as the manifest spells it.
        name: String,
    },
    /// Read the package's packument from an npm-compatible HTTP registry.
    Npm {
        /// Registry root URL (such as `https://registry.npmjs.org` or
        /// `https://npm.pkg.github.com`).
        registry: String,
        /// The package name as `package.json` spells it.
        name: String,
    },
    /// Run this argv in `dir`; it exits zero and prints the version when the
    /// registry has it.
    Query {
        /// The expanded command.
        argv: Vec<String>,
        /// The package directory, where the publisher's registry config
        /// (`bunfig.toml`, `.npmrc`) is in effect.
        dir: PathBuf,
    },
    /// No registry check: the publish succeeds on a zero exit, or on stderr
    /// saying the version already exists.
    Unchecked,
}

impl Check {
    /// Whether the registry lists `version` right now.
    ///
    /// # Errors
    ///
    /// Returns an error when:
    ///
    /// - the crates.io index answers with a status other than 200 or 404;
    /// - the crates.io index answers with a line that is not a JSON version
    ///   record;
    /// - a `query` cannot be started or times out.
    ///
    /// A `query` that exits non-zero gives an answer instead of an error: the
    /// version is not listed.
    ///
    /// Only a registry that gave no answer is a [`lookup::Unavailable`]. That
    /// covers an index request that could not connect or timed out, an index
    /// 5xx, and a `query` that timed out. A line that does not parse and a
    /// `query` that cannot be started stay errors.
    ///
    /// A crate is read from the sparse index at `index`, such as
    /// [`CRATES_IO_INDEX`].
    ///
    /// A `query` runs with `env` set. `release` passes the registry token
    /// under the variable its publisher reads, because a query against a
    /// private registry needs the same credential. A check that publishes
    /// nothing passes none.
    pub fn lists(&self, index: &str, version: &str, env: &[(&str, &str)]) -> Result<bool> {
        self.lists_with_token(index, version, env, None)
    }

    /// Resolve the bearer token to send on an HTTP registry check.
    ///
    /// Returns an explicit non-empty `registry_token` when present.
    /// Otherwise, returns `github_token` only when `self` is [`Self::Npm`]
    /// targeting exact-origin GitHub Packages
    /// ([`npm::is_github_packages_registry`]).
    /// Never returns `github_token` for any other registry or check kind.
    #[must_use]
    pub fn bearer_token<'a>(
        &self,
        registry_token: Option<&'a str>,
        github_token: Option<&'a str>,
    ) -> Option<&'a str> {
        if let Some(explicit) = registry_token.filter(|val| !val.is_empty()) {
            return Some(explicit);
        }
        match self {
            Self::Npm { registry, name: _ } if is_github_packages_registry(registry) => {
                github_token.filter(|val| !val.is_empty())
            }
            Self::CratesIo { name: _ }
            | Self::Npm {
                registry: _,
                name: _,
            }
            | Self::Query { argv: _, dir: _ }
            | Self::Unchecked => None,
        }
    }

    /// Like [`Self::lists`], using `token` directly for [`Self::Npm`] checks
    /// before falling back to known npm token variables in `env` (reading
    /// `GITHUB_TOKEN` only when targeting exact-origin
    /// `https://npm.pkg.github.com`).
    ///
    /// Pass the caller's configured registry token here so custom
    /// `--registry-token-env` variable names authenticate private npm probes
    /// without scanning arbitrary environment variables.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::lists`].
    pub fn lists_with_token(
        &self,
        index: &str,
        version: &str,
        env: &[(&str, &str)],
        token: Option<&str>,
    ) -> Result<bool> {
        match self {
            Self::CratesIo { name } => crates_io_lists(index, name, version),
            Self::Npm { registry, name } => {
                let effective = token
                    .filter(|val| !val.is_empty())
                    .or_else(|| npm_token_from_env(registry, env));
                npm_version_ready(registry, name, version, effective)
            }
            Self::Query { argv, dir } => query_lists(argv, dir, version, env),
            Self::Unchecked => Ok(false),
        }
    }
}

const NPM_TOKEN_ENV_KEYS: [&str; 3] = ["BUN_CONFIG_TOKEN", "NPM_TOKEN", "NODE_AUTH_TOKEN"];

fn npm_token_from_env<'a>(registry: &str, env: &[(&str, &'a str)]) -> Option<&'a str> {
    let github_key = is_github_packages_registry(registry).then_some("GITHUB_TOKEN");
    NPM_TOKEN_ENV_KEYS
        .into_iter()
        .chain(github_key)
        .find_map(|key| {
            env.iter()
                .find(|(k, v)| *k == key && !v.is_empty())
                .map(|(_, val)| *val)
        })
}

/// Run a `query` in `dir`: listed when it exits zero and one of its stdout
/// lines, trimmed of whitespace and quotes, is `version`.
fn query_lists(argv: &[String], dir: &Path, version: &str, env: &[(&str, &str)]) -> Result<bool> {
    match process::run_in(argv, dir, env, QUERY_TIMEOUT) {
        Ok(stdout) => Ok(stdout
            .lines()
            .any(|line| line.trim().trim_matches(['"', '\'']) == version)),
        Err(error) if is_exit_failure(&error) => Ok(false),
        Err(error) if error.is::<process::TimedOut>() => Err(lookup::unavailable(error)),
        Err(error) => Err(error),
    }
}

/// Whether an error from [`process::run_in`] is the command exiting non-zero.
/// A `query` uses that exit for "not listed". A failure to run it is another
/// case.
fn is_exit_failure(error: &anyhow::Error) -> bool {
    error.downcast_ref::<process::ExitFailure>().is_some()
}

/// Ask `check` until it lists `version`. Pause between asks, using each entry
/// of `delays` in turn.
/// A crate is read from `index`, and a `query` runs with `env` set, as
/// [`Check::lists`] describes.
///
/// The publish already happened. A failed check (an index timeout, a 5xx)
/// therefore counts as "not listed yet" for that round and does not fail the
/// release. Only the last round's error is reported.
///
/// # Errors
///
/// Returns an error when the registry still does not list `version` after the
/// last pause, carrying the last round's check error when it had one.
pub fn wait_listed(
    check: &Check,
    index: &str,
    coord: &str,
    version: &str,
    env: &[(&str, &str)],
    delays: &[Duration],
) -> Result<()> {
    wait_listed_with_token(check, index, coord, version, env, None, delays)
}

/// Like [`wait_listed`], passing an explicit `token` through to
/// [`Check::lists_with_token`].
///
/// # Errors
///
/// Returns the same errors as [`wait_listed`].
pub fn wait_listed_with_token(
    check: &Check,
    index: &str,
    coord: &str,
    version: &str,
    env: &[(&str, &str)],
    token: Option<&str>,
    delays: &[Duration],
) -> Result<()> {
    let mut last_error = None;
    for delay in delays {
        thread::sleep(*delay);
        match check.lists_with_token(index, version, env, token) {
            Ok(true) => return Ok(()),
            Ok(false) => {
                last_error = None;
                check_npm_lifecycle_terminal(check, coord, version, env, token)?;
            }
            Err(error) => last_error = Some(error),
        }
    }
    if let Some(error) = last_error {
        return Err(error.context(format!(
            "{coord}: the registry check failed after the publish"
        )));
    }
    bail!("{coord}: the publisher exited zero, but the registry does not list {version}")
}

/// Fail fast when npm's version lifecycle endpoint reports a terminal or
/// approval-gated state (`blocked`, `deleted`, or `staged`) while waiting for
/// an accepted upload to become installable.
fn check_npm_lifecycle_terminal(
    check: &Check,
    coord: &str,
    version: &str,
    env: &[(&str, &str)],
    token: Option<&str>,
) -> Result<()> {
    let Check::Npm { registry, name } = check else {
        return Ok(());
    };
    let Some(effective) = token
        .filter(|val| !val.is_empty())
        .or_else(|| npm_token_from_env(registry, env))
    else {
        return Ok(());
    };
    match npm_version_status(registry, name, version, effective) {
        Ok(Some(NpmVersionLifecycle::Blocked)) => {
            bail!("{coord}: npm registry blocked version {version} during validation")
        }
        Ok(Some(NpmVersionLifecycle::Deleted)) => {
            bail!("{coord}: npm registry reports version {version} was deleted")
        }
        Ok(Some(NpmVersionLifecycle::Staged)) => bail!(
            "{coord}: npm registry staged version {version} for manual approval; approve it before finalizing the release"
        ),
        Ok(Some(NpmVersionLifecycle::Published | NpmVersionLifecycle::Validating) | None)
        | Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests;
