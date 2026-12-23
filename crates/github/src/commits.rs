//! GitHub-Verified commit creation on a branch via `ctl-forge`'s
//! `cynic`-checked GraphQL `createCommitOnBranch` mutation and generated REST
//! git refs API.
//!
//! Each commit is authored on a throwaway `verctl-staging/` ref before the
//! target branch is created or force-updated, so an open Version PR is never
//! reset to its base. Target updates use last-writer-wins force semantics,
//! matching Git Smart HTTP push.

use std::collections::BTreeSet;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ctl_core::forge::github::generated::types::GitUpdateRefBody;
use ctl_core::forge::github::graphql::{CreateCommitOnBranchRequest, GraphQlFileAddition};
use ctl_core::forge::github::{GitHubClient, GitHubError};
use verctl_core::repo::Repo;

use crate::{block, client, encode_ref_path, percent_encode_segment, read_http_bytes};

/// Monotonic counter so concurrent or same-nanosecond staging refs stay unique.
static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// One file addition or update for GitHub GraphQL `createCommitOnBranch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAddition {
    /// Repository-relative POSIX path.
    pub path: String,
    /// Clean-filtered file bytes (encoded as base64 for GraphQL).
    pub contents: Vec<u8>,
}

/// Inputs for authoring a GitHub-Verified commit on `branch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchCommitRequest {
    /// Target branch name without `refs/heads/` (for example
    /// `verctl/release/main`).
    pub branch: String,
    /// Full hex SHA of the parent commit already present on GitHub.
    pub base_sha: String,
    /// Commit message (first line becomes `headline`; remainder becomes
    /// `body`).
    pub message: String,
    /// Added or modified regular files (and updates to existing `100755`
    /// files).
    pub additions: Vec<FileAddition>,
    /// Repository-relative POSIX paths removed from the tree.
    pub deletions: Vec<String>,
}

/// Creates a GitHub-Verified commit on `request.branch` rooted at
/// `request.base_sha` and returns the resulting commit SHA.
///
/// The commit is always authored on a short-lived `verctl-staging/` ref rooted
/// at `base_sha`, outside the target branch's namespace.
/// `request.branch` is then created at that commit SHA, or force-updated via
/// `PATCH /git/refs` (last-writer-wins) when it already exists, and the staging
/// ref is deleted on both success and failure.
///
/// # Errors
///
/// Returns an error when `request.branch` or `request.base_sha` is empty, when
/// no additions or deletions are supplied, when ref creation or update fails,
/// or when GraphQL `createCommitOnBranch` returns errors.
pub fn commit_on_branch(token: &str, repo: &Repo, request: &BranchCommitRequest) -> Result<String> {
    block(async {
        let gh = client(token)?;
        commit_on_branch_with(&gh, repo, request).await
    })
}

pub(crate) async fn commit_on_branch_with(
    gh: &GitHubClient,
    repo: &Repo,
    request: &BranchCommitRequest,
) -> Result<String> {
    ensure!(
        !request.branch.is_empty(),
        "target branch must not be empty"
    );
    ensure!(!request.base_sha.is_empty(), "base_sha must not be empty");
    ensure!(
        !request.additions.is_empty() || !request.deletions.is_empty(),
        "commit must include at least one addition or deletion"
    );
    let mut seen_paths = BTreeSet::new();
    for path in request
        .additions
        .iter()
        .map(|entry| entry.path.as_str())
        .chain(request.deletions.iter().map(String::as_str))
    {
        ensure!(
            seen_paths.insert(path),
            "duplicate path in GraphQL fileChanges: {path}"
        );
    }

    let staging = staging_branch_name(&request.branch, &request.base_sha);
    create_ref(gh, repo, &staging, &request.base_sha)
        .await
        .with_context(|| format!("create staging branch refs/heads/{staging}"))?;
    let outcome = async {
        let oid = create_verified_commit(gh, repo, &staging, request).await?;
        publish_ref(gh, repo, &request.branch, &oid).await?;
        Ok(oid)
    }
    .await;
    if delete_ref(gh, repo, &staging).await.is_err() {
        let _ = delete_ref(gh, repo, &staging).await;
    }
    outcome
}

fn staging_branch_name(branch: &str, base_sha: &str) -> String {
    let short = base_sha.get(..8).unwrap_or(base_sha);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| dur.as_nanos());
    let seq = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(
        "verctl-staging/{branch}/{short}-{}-{nanos}-{seq}",
        process::id()
    )
}

async fn create_ref(
    gh: &GitHubClient,
    repo: &Repo,
    branch: &str,
    sha: &str,
) -> Result<(), GitHubError> {
    gh.create_ref(
        &repo.owner,
        &repo.name,
        &format!("refs/heads/{branch}"),
        sha,
    )
    .await
    .map(|_| ())
}

async fn publish_ref(gh: &GitHubClient, repo: &Repo, branch: &str, sha: &str) -> Result<()> {
    match create_ref(gh, repo, branch, sha).await {
        Ok(()) => Ok(()),
        Err(error) if is_ref_already_exists(&error) => {
            force_update_ref(gh, repo, branch, sha).await
        }
        Err(error) => Err(error).with_context(|| format!("create branch refs/heads/{branch}")),
    }
}

fn is_ref_already_exists(error: &GitHubError) -> bool {
    matches!(
        error,
        GitHubError::HttpStatus {
            operation: _,
            status: 422,
            rate_limit_remaining: _,
            retry_after: _,
            body,
        } if body.contains("Reference already exists")
    )
}

async fn force_update_ref(gh: &GitHubClient, repo: &Repo, branch: &str, sha: &str) -> Result<()> {
    let url = format!(
        "{}/repos/{}/{}/git/refs/{}",
        gh.api_base_url(),
        percent_encode_segment(&repo.owner),
        percent_encode_segment(&repo.name),
        encode_ref_path(&format!("heads/{branch}")),
    );
    let body = GitUpdateRefBody {
        sha: sha.to_owned(),
        force: Some(true),
    };
    let response = gh
        .http_client()
        .patch(&url)
        .json(&body)
        .send()
        .await
        .map_err(|source| GitHubError::Transport {
            operation: "git_update_ref",
            source: source.without_url(),
        })
        .with_context(|| format!("force-update branch refs/heads/{branch}"))?;
    read_http_bytes(gh, "git_update_ref", response)
        .await
        .with_context(|| format!("force-update branch refs/heads/{branch}"))?;
    Ok(())
}

async fn delete_ref(gh: &GitHubClient, repo: &Repo, branch: &str) -> Result<()> {
    let url = format!(
        "{}/repos/{}/{}/git/refs/{}",
        gh.api_base_url(),
        percent_encode_segment(&repo.owner),
        percent_encode_segment(&repo.name),
        encode_ref_path(&format!("heads/{branch}")),
    );
    let response = gh
        .http_client()
        .delete(&url)
        .send()
        .await
        .map_err(|source| GitHubError::Transport {
            operation: "git_delete_ref",
            source: source.without_url(),
        })
        .with_context(|| format!("delete branch refs/heads/{branch}"))?;
    read_http_bytes(gh, "git_delete_ref", response)
        .await
        .with_context(|| format!("delete branch refs/heads/{branch}"))?;
    Ok(())
}

async fn create_verified_commit(
    gh: &GitHubClient,
    repo: &Repo,
    branch: &str,
    request: &BranchCommitRequest,
) -> Result<String> {
    let (headline, body) = split_commit_message(&request.message);
    let additions: Vec<GraphQlFileAddition> = request
        .additions
        .iter()
        .map(|entry| GraphQlFileAddition {
            path: entry.path.clone(),
            contents_base64: STANDARD.encode(&entry.contents),
        })
        .collect();
    let slug = format!("{}/{}", repo.owner, repo.name);
    let gql_request = CreateCommitOnBranchRequest::builder()
        .repository_name_with_owner(&slug)
        .branch_name(branch)
        .expected_head_oid(&request.base_sha)
        .headline(headline)
        .maybe_body(body)
        .additions(&additions)
        .deletions(&request.deletions)
        .build();
    gh.create_commit_on_branch(&gql_request)
        .await
        .with_context(|| format!("createCommitOnBranch on {branch}"))
}

/// Splits a Git commit message into `(headline, optional body)`.
fn split_commit_message(message: &str) -> (&str, Option<&str>) {
    match message.split_once('\n') {
        Some((first, rest)) => {
            let trimmed_rest = rest.trim();
            let body = (!trimmed_rest.is_empty()).then_some(trimmed_rest);
            (first.trim(), body)
        }
        None => (message.trim(), None),
    }
}

#[cfg(test)]
mod tests;
