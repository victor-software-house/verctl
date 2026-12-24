//! GitHub REST (`2026-03-10`) and GraphQL client for `verctl` pull requests,
//! Releases, drafts, tags, branch rules, and workflow runs, backed by
//! `ctl-core`'s `ctl-forge` crate.

use std::env;

use anyhow::{Context, Error, Result};
use ctl_core::forge::github::{GitHubClient, GitHubConfig, GitHubError};
use ctl_core::forge::hosts::is_loopback_http_url;
use ctl_core::forge::{AllowedHosts, BlockingRunner, TokenResolver};
use ctl_core::text::StrExt;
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
    let unavailable = error.is_transient();
    let error = Error::new(error).context(context);
    if unavailable { lookup::unavailable(error) } else { error }
}

/// A GitHub client for `token` pinned to `X-GitHub-Api-Version: 2026-03-10`.
///
/// Honors `GITHUB_API_URL` (and `GITHUB_GRAPHQL_URL`) when set, as on a GitHub
/// Enterprise Server or a loopback mock server in tests; otherwise uses
/// `https://api.github.com`.
pub(crate) fn client(token: &str) -> Result<GitHubClient> {
    let mut allowed_hosts = AllowedHosts::github_default().with_url(&github_server_url());
    let api_base_url = env::var("GITHUB_API_URL")
        .ok()
        .and_then(|value| value.non_blank().map(str::to_owned));
    if let Some(base) = api_base_url.as_deref() {
        allowed_hosts = allowed_hosts.with_url(base);
    }

    let api_is_loopback = api_base_url.as_deref().is_some_and(is_loopback_http_url);
    let env_graphql_url = env::var("GITHUB_GRAPHQL_URL")
        .ok()
        .and_then(|value| value.non_blank().map(str::to_owned));
    let graphql_url = match (api_is_loopback, env_graphql_url) {
        (true, Some(url)) if is_loopback_http_url(&url) => Some(url),
        (true, _) => api_base_url
            .as_deref()
            .map(|base| format!("{}/graphql", base.trim_end_matches('/'))),
        (false, url) => url,
    };
    if let Some(url) = graphql_url.as_deref() {
        allowed_hosts = allowed_hosts.with_url(url);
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
    let graphql_url = format!("{}/graphql", base_uri.trim_end_matches('/'));
    let config = GitHubConfig::builder()
        .api_base_url(base_uri)
        .graphql_url(graphql_url)
        .allowed_hosts(AllowedHosts::github_default().with_url(base_uri))
        .token_resolver(TokenResolver::fixed(token))
        .user_agent(format!("verctl/{}", env!("CARGO_PKG_VERSION")))
        .build();
    GitHubClient::new(&config).expect("GitHub test client")
}

pub(crate) fn block<F, T>(fut: F) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    BlockingRunner::new().context("tokio")?.block_on(fut)
}

#[cfg(test)]
mod tests;
