//! GitHub REST (`2026-03-10`) and GraphQL client for `verctl` pull requests,
//! Releases, drafts, tags, branch rules, and workflow runs, backed by
//! `ctl-core`'s `ctl-forge` crate.

use std::{env, fmt};

use anyhow::{Context, Error, Result};
use bytes::Bytes;
use ctl_core::forge::github::generated::client::Error as RestError;
use ctl_core::forge::github::{GitHubClient, GitHubConfig, GitHubError};
use ctl_core::forge::{AllowedHosts, BlockingRunner, TokenResolver};
use ctl_core::git::normalize_host;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use verctl_core::env::github_server_url;
pub use verctl_core::env::{
    default_branch_of, event_default_branch, event_is_merge_group, is_merge_group,
    pull_request_number, write_github_output as write_output,
};
use verctl_core::lookup;
pub use verctl_core::repo::{Repo, parse_remote, parse_slug};

mod actions;
mod asset_upload;
mod commits;
mod drafts;
mod pulls;
mod release_assets;
mod release_state;
mod releases;

pub use actions::{ActiveRun, active_run, branch_rule_types, fetch_oidc_token};
pub use asset_upload::asset_content_type;
pub use commits::{BranchCommitRequest, FileAddition, commit_on_branch};
#[cfg(test)]
use drafts::{open_draft_with, publish_draft_with};
pub use pulls::{
    AutoMergeMethod, ExistingPr, OpenPr, PullAuthor, close_pr, create_pr, disable_auto_merge,
    enable_auto_merge, existing_pr, open_pr, pull_author, pull_labels, pull_request_is_version_pr,
    update_pr,
};
#[cfg(test)]
use pulls::{
    close_pr_with, disable_auto_merge_with, enable_auto_merge_with, open_pr_with, pull_author_with,
};
pub use release_assets::{
    AssetFile, asset_sha256, download_release_assets, upload_release_asset, upload_to_release,
    uploaded_assets,
};
#[cfg(test)]
use release_assets::{
    Target, asset_sha256_with, download_release_assets_with, upload_release_asset_with,
};
pub use release_state::{
    ReleaseList, ReleaseRecord, ReleaseState, release_state, release_state_for,
};
#[cfg(test)]
use release_state::{find_release, release_state_for_with, release_state_with};
pub(crate) use releases::release_error;
pub use releases::{
    DraftState, ExistingRelease, NewRelease, PackageUpload, Stage, TAG_PROOF_DELAYS,
    ensure_release, ensure_vendored_release, open_draft, prove_tag, publish_draft, read_release,
    read_release_for, release_url, write_draft_body,
};
#[cfg(test)]
use releases::{
    ReleaseRefused, ensure_release_with, ensure_vendored_release_with, prove_tag_with,
    read_release_with,
};

/// Actions sets `GITHUB_REPOSITORY`. Locally, `origin` is the contract.
///
/// # Errors
///
/// Returns an error when `GITHUB_REPOSITORY` is set but is not `owner/name`,
/// or, without it, when the `origin` URL cannot be read or is not a GitHub
/// remote. Without `GITHUB_REPOSITORY`, the error is a
/// [`lookup::Unavailable`]: the repository names no GitHub repository to ask.
/// A malformed `GITHUB_REPOSITORY` is a setting to fix, so it stays unmarked.
pub fn repo_with(origin_url: impl FnOnce() -> Result<String>) -> Result<Repo> {
    if let Ok(slug) = env::var("GITHUB_REPOSITORY")
        && !slug.is_empty()
    {
        return parse_slug(&slug);
    }
    origin_url()
        .and_then(|url| parse_remote(url.trim()))
        .map_err(lookup::unavailable)
}

/// The branch a Version PR targets: `GITHUB_REF_NAME`, else
/// `VERCTL_DEFAULT_BRANCH`, else the branch `origin/HEAD` names.
///
/// If none of them is set, the call fails instead of guessing.
/// A repository whose default is not `main` would otherwise get a Version PR
/// against a branch it does not release from.
///
/// # Errors
///
/// Returns an error when none of those three sources names a branch.
pub fn base_branch_with(
    configured: Option<String>,
    upstream: impl FnOnce() -> Option<String>,
) -> Result<String> {
    if let Ok(name) = env::var("GITHUB_REF_NAME")
        && !name.is_empty()
    {
        return Ok(name);
    }
    configured
        .or_else(upstream)
        .context(
            "cannot tell which branch the Version PR targets: set VERCTL_DEFAULT_BRANCH, or run `git remote set-head origin --auto`",
        )
}

/// `error` under `context`, marked as a [`lookup::Unavailable`] when GitHub
/// gave no answer: transport failure, 5xx HTTP status, or rate-limit refusal.
///
/// Any other answer, such as a 401 or a plain 403, stays an unmarked error.
pub(crate) fn lookup_failed(error: GitHubError, context: String) -> Error {
    let unavailable = error.is_rate_limited()
        || matches!(
            &error,
            GitHubError::Transport {
                operation: _,
                source: _,
            } | GitHubError::HttpStatus {
                operation: _,
                status: 500..=599,
                rate_limit_remaining: _,
                retry_after: _,
                body: _,
            }
        );
    let error = Error::new(error).context(context);
    if unavailable { lookup::unavailable(error) } else { error }
}

pub(crate) const fn is_not_found(error: &GitHubError) -> bool {
    matches!(
        error,
        GitHubError::HttpStatus {
            operation: _,
            status: 404,
            rate_limit_remaining: _,
            retry_after: _,
            body: _,
        }
    )
}

/// Converts a `progeny`-generated REST error into [`GitHubError`], redacting
/// credentials from every response body and preserving rate-limit headers.
pub(crate) async fn map_rest_error<E: fmt::Debug>(
    client: &GitHubClient,
    operation: &'static str,
    error: RestError<E>,
) -> GitHubError {
    match error {
        RestError::Request(source) => GitHubError::Transport {
            operation,
            source: source.without_url(),
        },
        RestError::Declared(resp) => {
            let status = resp.status().as_u16();
            let rate_limit_remaining = parse_rate_limit_remaining(resp.headers());
            let retry_after = parse_retry_after(resp.headers());
            let raw = resp
                .raw_body()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
            let detail = raw.unwrap_or_else(|| format!("{:?}", resp.into_value()));
            GitHubError::HttpStatus {
                operation,
                status,
                rate_limit_remaining,
                retry_after,
                body: client.token().redact(detail.trim()),
            }
        }
        RestError::UnexpectedStatus(resp) => {
            let status = resp.status().as_u16();
            let rate_limit_remaining = parse_rate_limit_remaining(resp.headers());
            let retry_after = parse_retry_after(resp.headers());
            let body = match resp.bytes().await {
                Ok(bytes) => {
                    let raw = String::from_utf8_lossy(&bytes);
                    client.token().redact(raw.trim())
                }
                Err(read_err) => client.token().redact(&read_err.without_url().to_string()),
            };
            GitHubError::HttpStatus {
                operation,
                status,
                rate_limit_remaining,
                retry_after,
                body,
            }
        }
        RestError::Decode(err) if !err.status().is_success() => GitHubError::HttpStatus {
            operation,
            status: err.status().as_u16(),
            rate_limit_remaining: None,
            retry_after: None,
            body: client.token().redact(&err.to_string()),
        },
        other @ (RestError::BodyRead(_)
        | RestError::Decode(_)
        | RestError::HeaderDecode(_)
        | RestError::BodyTooLarge(_)
        | RestError::DegradedPage(_)
        | RestError::UnsendablePath {
            parameter: _,
            rendered: _,
        }) => GitHubError::Decode {
            operation,
            message: client.token().redact(&other.to_string()),
        },
    }
}

pub(crate) fn parse_rate_limit_remaining(headers: &HeaderMap) -> Option<u64> {
    headers
        .get("x-ratelimit-remaining")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
}

pub(crate) fn parse_retry_after(headers: &HeaderMap) -> Option<String> {
    headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

/// Percent-encodes a single URL path segment per RFC 3986 unreserved bytes.
pub(crate) fn percent_encode_segment(segment: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Percent-encodes a multi-segment Git ref path (such as `tags/v1.0.0` or
/// `heads/verctl/release/main`), preserving literal `/` separators between
/// segments while encoding special characters inside each segment.
pub(crate) fn encode_ref_path(ref_path: &str) -> String {
    ref_path
        .split('/')
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// Reads a raw `reqwest::Response` and converts non-success HTTP status codes
/// into [`GitHubError::HttpStatus`] with rate-limit headers and redacted body.
pub(crate) async fn read_http_bytes(
    gh: &GitHubClient,
    operation: &'static str,
    response: reqwest::Response,
) -> Result<Bytes, GitHubError> {
    let status = response.status();
    let rate_limit_remaining = parse_rate_limit_remaining(response.headers());
    let retry_after = parse_retry_after(response.headers());
    let bytes = response
        .bytes()
        .await
        .map_err(|source| GitHubError::Transport {
            operation,
            source: source.without_url(),
        })?;
    if !status.is_success() {
        let raw = String::from_utf8_lossy(&bytes);
        return Err(GitHubError::HttpStatus {
            operation,
            status: status.as_u16(),
            rate_limit_remaining,
            retry_after,
            body: gh.token().redact(raw.trim()),
        });
    }
    Ok(bytes)
}

/// A GitHub client for `token` pinned to `X-GitHub-Api-Version: 2026-03-10`.
///
/// Honors `GITHUB_API_URL` (and `GITHUB_GRAPHQL_URL`) when set, as on a GitHub
/// Enterprise Server or a loopback mock server in tests; otherwise uses
/// `https://api.github.com`.
pub(crate) fn client(token: &str) -> Result<GitHubClient> {
    let mut allowed_hosts = AllowedHosts::github_default();
    if let Some(host) = extract_https_host(&github_server_url()) {
        allowed_hosts = allowed_hosts.with_extra(&host);
    }

    let api_base_url = env::var("GITHUB_API_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if let Some(base) = api_base_url.as_deref() {
        if let Some(loopback) = parse_loopback_http_host(base) {
            allowed_hosts = allowed_hosts
                .with_extra(&loopback)
                .allow_insecure_loopback_http();
        } else if let Some(host) = extract_https_host(base) {
            allowed_hosts = allowed_hosts.with_extra(&host);
        }
    }

    let api_is_loopback = api_base_url
        .as_deref()
        .is_some_and(|base| parse_loopback_http_host(base).is_some());
    let env_graphql_url = env::var("GITHUB_GRAPHQL_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let graphql_url = if api_is_loopback {
        match env_graphql_url {
            Some(url) if parse_loopback_http_host(&url).is_some() => Some(url),
            _ => api_base_url
                .as_deref()
                .map(|base| format!("{}/graphql", base.trim_end_matches('/'))),
        }
    } else {
        env_graphql_url
    };
    if let Some(url) = graphql_url.as_deref() {
        if let Some(loopback) = parse_loopback_http_host(url) {
            allowed_hosts = allowed_hosts
                .with_extra(&loopback)
                .allow_insecure_loopback_http();
        } else if let Some(host) = extract_https_host(url) {
            allowed_hosts = allowed_hosts.with_extra(&host);
        }
    }

    let config = GitHubConfig::builder()
        .maybe_api_base_url(api_base_url)
        .maybe_graphql_url(graphql_url)
        .allowed_hosts(allowed_hosts)
        .token_resolver(TokenResolver::fixed(token))
        .user_agent(format!("verctl/{}", env!("CARGO_PKG_VERSION")))
        .build();
    GitHubClient::new(&config).context("GitHub client")
}

#[cfg(test)]
pub(crate) fn client_with_base(token: &str, base_uri: &str) -> GitHubClient {
    let mut allowed_hosts = AllowedHosts::github_default();
    if let Some(loopback) = parse_loopback_http_host(base_uri) {
        allowed_hosts = allowed_hosts
            .with_extra(&loopback)
            .allow_insecure_loopback_http();
    } else if let Some(host) = extract_https_host(base_uri) {
        allowed_hosts = allowed_hosts.with_extra(&host);
    }
    let graphql_url = format!("{}/graphql", base_uri.trim_end_matches('/'));
    let config = GitHubConfig::builder()
        .api_base_url(base_uri)
        .graphql_url(graphql_url)
        .allowed_hosts(allowed_hosts)
        .token_resolver(TokenResolver::fixed(token))
        .user_agent(format!("verctl/{}", env!("CARGO_PKG_VERSION")))
        .build();
    GitHubClient::new(&config).expect("GitHub test client")
}

fn parse_loopback_http_host(raw: &str) -> Option<String> {
    let rest = raw.trim().strip_prefix("http://")?;
    let authority = rest.split('/').next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = normalize_host(host_port);
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1").then_some(host)
}

fn extract_https_host(raw: &str) -> Option<String> {
    let rest = raw.trim().strip_prefix("https://")?;
    let authority = rest.split('/').next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = normalize_host(host_port);
    (!host.is_empty()).then_some(host)
}

pub(crate) fn block<F, T>(fut: F) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    BlockingRunner::new().context("tokio")?.block_on(fut)
}

#[cfg(test)]
mod tests;
