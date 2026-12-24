//! Shared environment variables, Actions event payload readers, and
//! `$GITHUB_OUTPUT` writing.

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::{env, fs};

use anyhow::{Context, Error, Result, anyhow};
use ctl_core::cache::{Cache, CachePolicy, Clock, Lifetime};
use ctl_core::forge::{Token, TokenResolver, run_token_command};
use ctl_core::text::StrExt;
use serde::Deserialize;

/// The environment variable that supplies a private signing key for
/// `release packslip`.
pub const PACKSLIP_KEY: &str = "VERCTL_PACKSLIP_KEY";

/// What every Version PR branch starts with. The rest is the base branch, so
/// each base gets its own Version PR and the name shows which one it is.
pub const VERSION_BRANCH_PREFIX: &str = "verctl/release/";

/// The branch the Version PR into `base` is pushed to:
/// `verctl/release/<base>`.
#[must_use]
pub fn version_branch(base: &str) -> String {
    format!("{VERSION_BRANCH_PREFIX}{base}")
}

/// Whether `branch` is a Version PR branch: [`VERSION_BRANCH_PREFIX`]
/// followed by a base branch name.
#[must_use]
pub fn is_version_branch(branch: &str) -> bool {
    branch
        .strip_prefix(VERSION_BRANCH_PREFIX)
        .is_some_and(|base| !base.is_empty())
}

/// Environment variable overriding the cache lifetime for tokens resolved
/// through `VERCTL_GITHUB_TOKEN_CMD` (defaults to 5 minutes; accepts `off`,
/// `process`, or durations such as `30s`, `5m`, `1h`).
pub const GITHUB_TOKEN_CMD_TTL_ENV: &str = "VERCTL_GITHUB_TOKEN_CMD_TTL";

/// Process-scoped cache for `VERCTL_GITHUB_TOKEN_CMD` output keyed by the
/// command string with a bounded 5-minute default TTL (overridable via
/// [`GITHUB_TOKEN_CMD_TTL_ENV`]).
static TOKEN_CMD_CACHE: Cache<String, Token> = Cache::new(CachePolicy::new());

/// Auth for the commands that call the GitHub API.
///
/// Resolves `GITHUB_TOKEN`, else `GH_TOKEN`, else `VERCTL_GITHUB_TOKEN_CMD`
/// through `ctl_core::forge::TokenResolver`, caching only command-resolved
/// tokens in [`ctl_core::cache::Cache`].
///
/// # Errors
///
/// Returns an error when neither `GITHUB_TOKEN` nor `GH_TOKEN` is set to a
/// non-empty value and `VERCTL_GITHUB_TOKEN_CMD` is unset or fails, or when
/// `VERCTL_GITHUB_TOKEN_CMD_TTL` is malformed.
pub fn resolve_token() -> Result<String> {
    try_env_token()?.ok_or_else(|| {
        anyhow!(
            "this command needs GITHUB_TOKEN or GH_TOKEN (Actions sets GITHUB_TOKEN; locally export the same token, since verctl does not read `gh` logins)"
        )
    })
}

/// Resolves `GITHUB_TOKEN`, else `GH_TOKEN`, else `VERCTL_GITHUB_TOKEN_CMD`.
///
/// Returns `Ok(None)` only when no credential source is configured. Errors
/// from executing `VERCTL_GITHUB_TOKEN_CMD` are propagated instead of being
/// treated as a missing token, and successful command results are cached per
/// command string under [`CachePolicy::default`] (5-minute TTL, 64-entry LRU),
/// overridable via `VERCTL_GITHUB_TOKEN_CMD_TTL`.
///
/// # Errors
///
/// Returns an error when `VERCTL_GITHUB_TOKEN_CMD` is configured but fails to
/// execute, exits non-zero, or emits an empty token, or when
/// `VERCTL_GITHUB_TOKEN_CMD_TTL` cannot be parsed as a [`Lifetime`].
pub fn try_env_token() -> Result<Option<String>> {
    try_env_token_with_cache(
        env::var("GITHUB_TOKEN").ok().as_deref(),
        env::var("GH_TOKEN").ok().as_deref(),
        env::var("VERCTL_GITHUB_TOKEN_CMD").ok().as_deref(),
        env::var(GITHUB_TOKEN_CMD_TTL_ENV).ok().as_deref(),
        &TOKEN_CMD_CACHE,
    )
}

pub(crate) fn try_env_token_with_cache<C: Clock>(
    github_token: Option<&str>,
    gh_token: Option<&str>,
    token_cmd: Option<&str>,
    ttl_override: Option<&str>,
    cache: &Cache<String, Token, C>,
) -> Result<Option<String>> {
    let resolver = TokenResolver::builder()
        .env_vars(vec!["GITHUB_TOKEN".to_owned(), "GH_TOKEN".to_owned()])
        .maybe_command(token_cmd.and_then(StrExt::non_blank).map(str::to_owned))
        .build();
    match (
        resolver.resolve_env_with(|key| match key {
            "GITHUB_TOKEN" => github_token.map(str::to_owned),
            "GH_TOKEN" => gh_token.map(str::to_owned),
            _ => None,
        }),
        resolver.command(),
    ) {
        (Some(token), _) => Ok(Some(token.expose().to_owned())),
        (None, Some(command)) => {
            let policy = token_cmd_policy(ttl_override)?;
            let token = cache.get_or_try_insert_with_policy(command.to_owned(), policy, || {
                run_token_command(command).map_err(Error::new)
            })?;
            Ok(Some(token.expose().to_owned()))
        }
        (None, None) => Ok(None),
    }
}

fn token_cmd_policy(raw_ttl: Option<&str>) -> Result<CachePolicy> {
    match raw_ttl.and_then(StrExt::non_blank) {
        Some(raw) => {
            let lifetime = Lifetime::parse(raw)
                .with_context(|| format!("invalid {GITHUB_TOKEN_CMD_TTL_ENV} `{raw}`"))?;
            Ok(CachePolicy::new().with_lifetime(lifetime))
        }
        None => Ok(CachePolicy::new()),
    }
}

/// `GITHUB_TOKEN`, else `GH_TOKEN`, else `VERCTL_GITHUB_TOKEN_CMD`, when set
/// to a non-empty value.
///
/// Prefer [`try_env_token`] so failures from `VERCTL_GITHUB_TOKEN_CMD` are
/// surfaced instead of collapsed into `None`.
#[must_use]
pub fn env_token() -> Option<String> {
    try_env_token().ok().flatten()
}

/// Append to `$GITHUB_OUTPUT`.
///
/// # Errors
///
/// Returns an error, naming `path`, when the file cannot be opened, read,
/// or written.
pub fn write_github_output(path: &Path, body: &str) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)
        .with_context(|| path.display().to_string())?;
    let end = file
        .metadata()
        .with_context(|| path.display().to_string())?
        .len();
    if end > 0 {
        let mut last = [0u8];
        file.seek(SeekFrom::Start(end - 1))
            .and_then(|_| file.read_exact(&mut last))
            .with_context(|| path.display().to_string())?;
        if last[0] != b'\n' {
            file.write_all(b"\n")
                .with_context(|| path.display().to_string())?;
        }
    }
    file.write_all(body.as_bytes())
        .with_context(|| path.display().to_string())
}

/// Parsed subset of a GitHub Actions `GITHUB_EVENT_PATH` webhook payload.
///
/// Every consumer of Actions event payloads in `verctl` reads through this type
/// instead of re-reading `GITHUB_EVENT_PATH` or re-declaring ad-hoc payload
/// structs. Mutable pull request metadata (such as labels or base branch) is
/// intentionally excluded because webhook snapshots go stale on reruns; read
/// live pull request state from the GitHub API using the pull request number.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct EventPayload {
    #[serde(default)]
    pull_request: Option<PullRequestPayload>,
    #[serde(default)]
    merge_group: Option<MergeGroupPayload>,
    #[serde(default)]
    repository: Option<RepositoryPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
struct PullRequestPayload {
    #[serde(default)]
    number: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
struct MergeGroupPayload {
    #[serde(default)]
    head_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
struct RepositoryPayload {
    #[serde(default)]
    default_branch: Option<String>,
}

impl EventPayload {
    /// Parse a GitHub Actions event JSON payload.
    ///
    /// # Errors
    ///
    /// Returns an error when `raw` is not valid JSON matching the expected
    /// object fields.
    pub fn parse(raw: &str) -> Result<Self> {
        serde_json::from_str(raw).context("parse GitHub Actions event payload")
    }

    /// Read and parse `GITHUB_EVENT_PATH`, or `Ok(None)` when the variable is
    /// unset or empty.
    ///
    /// # Errors
    ///
    /// Returns an error when `GITHUB_EVENT_PATH` is set to a non-empty path
    /// that cannot be read or parsed as JSON.
    pub fn from_env() -> Result<Option<Self>> {
        let Ok(path) = env::var("GITHUB_EVENT_PATH") else {
            return Ok(None);
        };
        if path.is_empty() {
            return Ok(None);
        }
        let raw =
            fs::read_to_string(&path).with_context(|| format!("read GITHUB_EVENT_PATH {path}"))?;
        Self::parse(&raw)
            .with_context(|| format!("parse GITHUB_EVENT_PATH {path}"))
            .map(Some)
    }

    /// The pull request number from `pull_request.number`, when present.
    #[must_use]
    pub const fn pull_request_number(&self) -> Option<u64> {
        match &self.pull_request {
            Some(pull) => pull.number,
            None => None,
        }
    }

    /// Whether the payload carries a `merge_group` object.
    #[must_use]
    pub const fn is_merge_group(&self) -> bool {
        self.merge_group.is_some()
    }

    /// The `merge_group.head_ref` string, when present.
    #[must_use]
    pub fn merge_group_head_ref(&self) -> Option<&str> {
        self.merge_group
            .as_ref()
            .and_then(|group| group.head_ref.as_deref())
    }

    /// The pull request number extracted from `merge_group.head_ref`, when
    /// present and formatted as
    /// `refs/heads/gh-readonly-queue/<base>/pr-<n>-<sha>`.
    #[must_use]
    pub fn queued_pull_request(&self) -> Option<u64> {
        self.merge_group_head_ref().and_then(queued_pull_request)
    }

    /// The non-empty `repository.default_branch` name, when present.
    #[must_use]
    pub fn default_branch(&self) -> Option<&str> {
        self.repository
            .as_ref()
            .and_then(|repo| repo.default_branch.as_deref())
            .filter(|name| !name.is_empty())
    }
}

/// The pull request number in a merge group's head ref,
/// `refs/heads/gh-readonly-queue/<base>/pr-<n>-<sha>`.
#[must_use]
pub fn queued_pull_request(head_ref: &str) -> Option<u64> {
    let (_, entry) = head_ref
        .strip_prefix("refs/heads/gh-readonly-queue/")?
        .rsplit_once('/')?;
    entry.strip_prefix("pr-")?.split('-').next()?.parse().ok()
}

/// The pull request number of a `pull_request` event payload, or `None` when
/// it does not parse or is another event's.
#[must_use]
pub fn pull_request_number(raw: &str) -> Option<u64> {
    EventPayload::parse(raw)
        .ok()
        .and_then(|event| event.pull_request_number())
}

/// Whether the Actions event is a merge queue's `merge_group` event, read
/// from its payload. Without an event it is `false`.
#[must_use]
pub fn event_is_merge_group() -> bool {
    EventPayload::from_env()
        .ok()
        .flatten()
        .is_some_and(|event| event.is_merge_group())
}

/// Whether an event payload is a `merge_group` event's.
#[must_use]
pub fn is_merge_group(raw: &str) -> bool {
    EventPayload::parse(raw).is_ok_and(|event| event.is_merge_group())
}

/// The repository's default branch named by the Actions event payload, or
/// `None` without an event.
#[must_use]
pub fn event_default_branch() -> Option<String> {
    EventPayload::from_env()
        .ok()
        .flatten()
        .and_then(|event| event.default_branch().map(str::to_owned))
}

/// `repository.default_branch` of an event payload, or `None` when it does
/// not parse or names none.
#[must_use]
pub fn default_branch_of(raw: &str) -> Option<String> {
    EventPayload::parse(raw)
        .ok()
        .and_then(|event| event.default_branch().map(str::to_owned))
}

/// The GitHub web base URL from `GITHUB_SERVER_URL`, with trailing slashes
/// removed, or `https://github.com` when unset or empty.
#[must_use]
pub fn github_server_url() -> String {
    github_server_url_from(env::var("GITHUB_SERVER_URL").ok().as_deref())
}

/// Resolve a `GITHUB_SERVER_URL` value, falling back to `https://github.com`
/// when absent or empty and trimming any trailing slashes.
#[must_use]
pub fn github_server_url_from(value: Option<&str>) -> String {
    value
        .map(str::trim)
        .map(|url| url.trim_end_matches('/'))
        .filter(|url| !url.is_empty())
        .unwrap_or("https://github.com")
        .to_owned()
}

/// Whether the process is running inside a CI environment, determined from
/// `GITHUB_ACTIONS` and `CI`.
#[must_use]
pub fn in_ci() -> bool {
    in_ci_from(
        env::var("CI").ok().as_deref(),
        env::var("GITHUB_ACTIONS").ok().as_deref(),
    )
}

/// Resolve CI presence from explicit `CI` and `GITHUB_ACTIONS` values.
///
/// Returns `true` when `GITHUB_ACTIONS` is `"true"` (case-insensitive) or
/// when `CI` is non-empty and not `"false"` or `"0"`.
#[must_use]
pub fn in_ci_from(ci: Option<&str>, github_actions: Option<&str>) -> bool {
    if github_actions
        .map(str::trim)
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        return true;
    }
    ci.map(str::trim).is_some_and(|value| {
        !value.is_empty() && !value.eq_ignore_ascii_case("false") && value != "0"
    })
}

/// Environment variables that `mise` sets in activated shells, `mise exec`,
/// and `mise run`.
pub const MISE_ENV_MARKERS: [&str; 5] = [
    "__MISE_DIFF",
    "__MISE_SESSION",
    "MISE_SHELL",
    "MISE_CONFIG_ROOT",
    "MISE_TASK_NAME",
];

/// Notice emitted once when a tool-invoking command runs outside `mise`.
pub const OUTSIDE_MISE_NOTICE: &str = "running outside mise; external tool versions on PATH are not guaranteed (pass --no-mise-notice or set VERCTL_NO_MISE_NOTICE=true to hide)";

/// Whether the process is running inside a `mise` environment (`mise activate`,
/// `mise exec`, or `mise run`).
#[must_use]
pub fn is_in_mise() -> bool {
    is_in_mise_from(|name| env::var(name).ok())
}

/// Resolve `mise` presence from an explicit environment lookup function.
#[must_use]
pub fn is_in_mise_from<F>(lookup: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    MISE_ENV_MARKERS
        .iter()
        .any(|key| lookup(key).is_some_and(|value| !value.is_blank()))
}

#[cfg(test)]
mod tests;
