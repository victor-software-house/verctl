//! GitHub-Verified commit creation on a branch via GraphQL
//! `createCommitOnBranch` (`commits` mutation), using a short-lived staging
//! ref + forced ref swap when updating an existing branch so an open Version PR
//! is never reset to its base and auto-closed.

use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use octocrab::Octocrab;
use octocrab::params::repos::Reference;
use serde::{Deserialize, Serialize};
use verctl_core::repo::Repo;

use crate::{block, client, is_not_found};

/// Monotonic counter so concurrent or same-nanosecond staging refs stay unique.
static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// GraphQL mutation that creates a GitHub-Verified GPG-signed commit directly
/// on `branch` for GitHub Apps, `GITHUB_TOKEN`, and personal access tokens.
const CREATE_COMMIT_MUTATION: &str = "mutation CreateVersionCommit($input: CreateCommitOnBranchInput!) { createCommitOnBranch(input: $input) { commit { oid } } }";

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
/// When `request.branch` does not exist yet, it is created at `base_sha` and
/// advanced in place via GraphQL `createCommitOnBranch`, then deleted on
/// error.
/// When `request.branch` already exists, the signed commit is authored on a
/// short-lived staging ref at `base_sha`.
/// `request.branch` is then force-updated to that commit SHA via
/// `PATCH /git/refs`, and the staging ref is always deleted so an open pull
/// request is never auto-closed.
///
/// # Errors
///
/// Returns an error when `request.branch` or `request.base_sha` is empty, when
/// no additions or deletions are supplied, when ref inspection/creation/update
/// fails, or when GraphQL `createCommitOnBranch` returns errors.
pub fn commit_on_branch(token: &str, repo: &Repo, request: &BranchCommitRequest) -> Result<String> {
    block(async {
        let crab = client(token)?;
        commit_on_branch_with(&crab, repo, request).await
    })
}

pub(crate) async fn commit_on_branch_with(
    crab: &Octocrab,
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

    let exists = branch_exists(crab, repo, &request.branch).await?;
    if !exists {
        create_ref(crab, repo, &request.branch, &request.base_sha).await?;
        let created = create_verified_commit(crab, repo, &request.branch, request).await;
        if created.is_err() {
            let _ = delete_ref(crab, repo, &request.branch).await;
        }
        return created;
    }

    let staging = staging_branch_name(&request.branch, &request.base_sha);
    create_ref(crab, repo, &staging, &request.base_sha).await?;
    let outcome = async {
        let oid = create_verified_commit(crab, repo, &staging, request).await?;
        force_update_ref(crab, repo, &request.branch, &oid).await?;
        Ok(oid)
    }
    .await;
    let _ = delete_ref(crab, repo, &staging).await;
    outcome
}

fn staging_branch_name(branch: &str, base_sha: &str) -> String {
    let short = base_sha.get(..8).unwrap_or(base_sha);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| dur.as_nanos());
    let seq = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(
        "{branch}--verctl-staging-{short}-{}-{nanos}-{seq}",
        process::id()
    )
}

async fn branch_exists(crab: &Octocrab, repo: &Repo, branch: &str) -> Result<bool> {
    let route = format!("/repos/{}/{}/git/ref/heads/{branch}", repo.owner, repo.name);
    match crab
        .get::<serde_json::Value, _, _>(route, None::<&()>)
        .await
    {
        Ok(_) => Ok(true),
        Err(error) if is_not_found(&error) => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspect branch {branch}")),
    }
}

#[derive(Serialize)]
struct CreateRefBody<'a> {
    #[serde(rename = "ref")]
    reference: String,
    sha: &'a str,
}

async fn create_ref(crab: &Octocrab, repo: &Repo, branch: &str, sha: &str) -> Result<()> {
    let route = format!("/repos/{}/{}/git/refs", repo.owner, repo.name);
    let body = CreateRefBody {
        reference: format!("refs/heads/{branch}"),
        sha,
    };
    let _: serde_json::Value = crab
        .post(route, Some(&body))
        .await
        .with_context(|| format!("create branch refs/heads/{branch}"))?;
    Ok(())
}

#[derive(Serialize)]
struct UpdateRefBody<'a> {
    sha: &'a str,
    force: bool,
}

async fn force_update_ref(crab: &Octocrab, repo: &Repo, branch: &str, sha: &str) -> Result<()> {
    let route = format!(
        "/repos/{}/{}/git/refs/heads/{branch}",
        repo.owner, repo.name
    );
    let body = UpdateRefBody { sha, force: true };
    let _: serde_json::Value = crab
        .patch(route, Some(&body))
        .await
        .with_context(|| format!("force-update branch refs/heads/{branch}"))?;
    Ok(())
}

async fn delete_ref(crab: &Octocrab, repo: &Repo, branch: &str) -> Result<()> {
    crab.git(&repo.owner, &repo.name)
        .delete_ref(&Reference::Branch(branch.to_owned()))
        .await
        .with_context(|| format!("delete branch refs/heads/{branch}"))
}

#[derive(Serialize)]
struct GraphqlRequest<'a> {
    query: &'a str,
    variables: CommitVariables<'a>,
}

#[derive(Serialize)]
struct CommitVariables<'a> {
    input: CreateCommitOnBranchInput<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateCommitOnBranchInput<'a> {
    branch: CommittableBranch<'a>,
    expected_head_oid: &'a str,
    message: CommitMessage<'a>,
    file_changes: FileChanges<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommittableBranch<'a> {
    repository_name_with_owner: String,
    branch_name: &'a str,
}

#[derive(Serialize)]
struct CommitMessage<'a> {
    headline: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<&'a str>,
}

#[derive(Serialize)]
struct FileChanges<'a> {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    additions: Vec<GraphqlAddition<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    deletions: Vec<GraphqlDeletion<'a>>,
}

#[derive(Serialize)]
struct GraphqlAddition<'a> {
    path: &'a str,
    contents: String,
}

#[derive(Serialize)]
struct GraphqlDeletion<'a> {
    path: &'a str,
}

#[derive(Deserialize)]
struct GraphqlResponse {
    #[serde(rename = "data")]
    body: Option<CreateCommitBody>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateCommitBody {
    create_commit_on_branch: Option<CreateCommitPayload>,
}

#[derive(Deserialize)]
struct CreateCommitPayload {
    commit: Option<CreatedCommit>,
}

#[derive(Deserialize)]
struct CreatedCommit {
    oid: String,
}

#[derive(Deserialize)]
struct GraphqlError {
    message: String,
}

async fn create_verified_commit(
    crab: &Octocrab,
    repo: &Repo,
    branch: &str,
    request: &BranchCommitRequest,
) -> Result<String> {
    let (headline, body) = split_commit_message(&request.message);
    let additions = request
        .additions
        .iter()
        .map(|entry| GraphqlAddition {
            path: &entry.path,
            contents: STANDARD.encode(&entry.contents),
        })
        .collect();
    let deletions = request
        .deletions
        .iter()
        .map(|path| GraphqlDeletion { path })
        .collect();

    let payload = GraphqlRequest {
        query: CREATE_COMMIT_MUTATION,
        variables: CommitVariables {
            input: CreateCommitOnBranchInput {
                branch: CommittableBranch {
                    repository_name_with_owner: format!("{}/{}", repo.owner, repo.name),
                    branch_name: branch,
                },
                expected_head_oid: &request.base_sha,
                message: CommitMessage { headline, body },
                file_changes: FileChanges {
                    additions,
                    deletions,
                },
            },
        },
    };

    let response: GraphqlResponse = crab
        .graphql(&payload)
        .await
        .with_context(|| format!("createCommitOnBranch on {branch}"))?;
    if !response.errors.is_empty() {
        let reasons: Vec<&str> = response
            .errors
            .iter()
            .map(|err| err.message.as_str())
            .collect();
        bail!(
            "GitHub createCommitOnBranch failed on {branch}: {}",
            reasons.join("; ")
        );
    }
    response
        .body
        .and_then(|body| body.create_commit_on_branch)
        .and_then(|payload| payload.commit)
        .map(|commit| commit.oid)
        .context("GitHub createCommitOnBranch returned no commit oid")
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
