use std::env;

use anyhow::{Context, Error, Result};
use ctl_core::forge::github::generated::client::{
    IssuesCreateCommentParams, PullsCreateParams, PullsGetParams, PullsListParams,
    PullsUpdateParams,
};
use ctl_core::forge::github::generated::types::read::PullRequest as ApiPullRequest;
use ctl_core::forge::github::generated::types::{
    CampaignState, IssuesListState, PullsCreateBody, PullsUpdateBody, ReposUpdateCommitCommentBody,
};
use ctl_core::forge::github::graphql::{
    AutoMergeMethod as ForgeAutoMergeMethod, EnablePullRequestAutoMergeRequest,
};
use ctl_core::forge::github::{GitHubClient, GitHubError};
use verctl_core::env::{self as release_env, EventPayload};
use verctl_core::repo::{Repo, parse_slug};

use crate::{block, client, map_rest_error};

/// An open pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingPr {
    /// Link to the pull request.
    pub url: String,
    /// The pull request number.
    pub number: u64,
    /// Full hex SHA of the pull request's base branch tip as GitHub reports it.
    pub base_sha: String,
    /// Pull request body text, when present.
    pub body: Option<String>,
}

/// An open pull request with auto-merge state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenPr {
    /// Link to the pull request.
    pub url: String,
    /// The pull request number.
    pub number: u64,
    /// Full hex SHA of the pull request's base branch tip.
    pub base_sha: String,
    /// Pull request body text, when present.
    pub body: Option<String>,
    /// Whether GitHub auto-merge is currently armed on this pull request.
    pub auto_merge_enabled: bool,
}

/// How GitHub should merge a pull request once required checks pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AutoMergeMethod {
    /// Target branch uses a merge queue; omit `mergeMethod`,
    /// `commitHeadline`, and `commitBody` so the queue controls them.
    MergeQueue,
    /// Target branch has no merge queue; squash under
    /// `<title> (#<number>)` with the pull request body.
    Squash,
}

/// The open pull request from `head` in this repository, if one exists,
/// including whether GitHub auto-merge is currently armed on it.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or the call that
/// lists pull requests fails.
pub fn open_pr(token: &str, repo: &Repo, head: &str) -> Result<Option<OpenPr>> {
    block(async {
        let gh = client(token)?;
        open_pr_with(&gh, repo, head).await
    })
}

pub(crate) async fn open_pr_with(
    gh: &GitHubClient,
    repo: &Repo,
    head: &str,
) -> Result<Option<OpenPr>> {
    let params = PullsListParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        state: Some(IssuesListState::Open),
        head: Some(format!("{}:{head}", repo.owner)),
        per_page: Some(1),
        base: None,
        direction: None,
        page: None,
        sort: None,
    };
    let pulls = match gh.rest().pulls_list(params).send().await {
        Ok(resp) => resp.into_value().body,
        Err(error) => {
            return Err(map_rest_error(gh, "pulls_list", error).await)
                .context("list pull requests");
        }
    };
    Ok(pulls.into_iter().next().and_then(|pull| {
        let url = pull.html_url?;
        let number = pull.number.and_then(|n| u64::try_from(n).ok())?;
        let base_sha = pull.base.and_then(|base| base.sha)?;
        Some(OpenPr {
            url,
            number,
            base_sha,
            body: pull.body,
            auto_merge_enabled: pull.auto_merge.is_some(),
        })
    }))
}

/// The open pull request from `head` in this repository, if one exists.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or the call that
/// lists pull requests fails.
pub fn existing_pr(token: &str, repo: &Repo, head: &str) -> Result<Option<ExistingPr>> {
    block(async {
        let gh = client(token)?;
        let open = open_pr_with(&gh, repo, head).await?;
        Ok(open.map(|pr| ExistingPr {
            url: pr.url,
            number: pr.number,
            base_sha: pr.base_sha,
            body: pr.body,
        }))
    })
}

/// Sets the title and body of pull request `number` and returns its URL.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built, the update
/// request fails, or the response carries no URL.
pub fn update_pr(token: &str, repo: &Repo, number: u64, title: &str, body: &str) -> Result<String> {
    block(async {
        let gh = client(token)?;
        let pull_number = i64::try_from(number).context("pull request number out of range")?;
        let params = PullsUpdateParams {
            owner: repo.owner.clone(),
            repo: repo.name.clone(),
            pull_number,
            body: Some(PullsUpdateBody {
                base: None,
                body: Some(body.to_owned()),
                maintainer_can_modify: None,
                state: None,
                title: Some(title.to_owned()),
            }),
        };
        let pr = match gh.rest().pulls_update(params).send().await {
            Ok(resp) => resp.into_value(),
            Err(error) => {
                return Err(map_rest_error(&gh, "pulls_update", error).await)
                    .context("update pull request");
            }
        };
        pr.html_url.context("updated PR has no html_url")
    })
}

/// Opens a pull request from `head` into `base`.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or the create
/// request fails, for example when `head` does not exist.
/// It also returns one when the response carries no URL.
pub fn create_pr(
    token: &str,
    repo: &Repo,
    title: &str,
    head: &str,
    base: &str,
    body: &str,
) -> Result<ExistingPr> {
    block(async {
        let gh = client(token)?;
        let params = PullsCreateParams {
            owner: repo.owner.clone(),
            repo: repo.name.clone(),
            body: PullsCreateBody {
                base: base.to_owned(),
                body: Some(body.to_owned()),
                draft: None,
                head: head.to_owned(),
                head_repo: None,
                issue: None,
                maintainer_can_modify: None,
                title: Some(title.to_owned()),
            },
        };
        let pr = match gh.rest().pulls_create(params).send().await {
            Ok(resp) => resp.into_value().body,
            Err(error) => {
                return Err(map_rest_error(&gh, "pulls_create", error).await)
                    .context("create pull request");
            }
        };
        let url = pr.html_url.context("created PR has no html_url")?;
        let number = pr
            .number
            .and_then(|n| u64::try_from(n).ok())
            .context("created PR has no number")?;
        let base_sha = pr
            .base
            .and_then(|base| base.sha)
            .context("created PR has no base sha")?;
        Ok(ExistingPr {
            url,
            number,
            base_sha,
            body: pr.body,
        })
    })
}

/// Posts `comment` on pull request `number`, closes it, and returns its URL.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built, the comment or
/// close request fails, or the closed pull request response carries no URL.
pub fn close_pr(token: &str, repo: &Repo, number: u64, comment: &str) -> Result<String> {
    block(async {
        let gh = client(token)?;
        close_pr_with(&gh, repo, number, comment).await
    })
}

pub(crate) async fn close_pr_with(
    gh: &GitHubClient,
    repo: &Repo,
    number: u64,
    comment: &str,
) -> Result<String> {
    let issue_number = i64::try_from(number).context("pull request number out of range")?;
    let comment_params = IssuesCreateCommentParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        issue_number,
        body: ReposUpdateCommitCommentBody {
            body: comment.to_owned(),
        },
    };
    if let Err(error) = gh.rest().issues_create_comment(comment_params).send().await {
        return Err(map_rest_error(gh, "issues_create_comment", error).await)
            .with_context(|| format!("comment on pull request #{number}"));
    }

    let update_params = PullsUpdateParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        pull_number: issue_number,
        body: Some(PullsUpdateBody {
            base: None,
            body: None,
            maintainer_can_modify: None,
            state: Some(CampaignState::Closed),
            title: None,
        }),
    };
    let closed = match gh.rest().pulls_update(update_params).send().await {
        Ok(resp) => resp.into_value(),
        Err(error) => {
            return Err(map_rest_error(gh, "pulls_update", error).await)
                .with_context(|| format!("close pull request #{number}"));
        }
    };
    closed.html_url.context("closed PR has no html_url")
}

/// Whether the pull request of this `pull_request` event is a Version PR by
/// the identity of the `version-pr-identity` design §1.
/// Its head repository is this repository, and its head branch is
/// `verctl/release/<base>` for the base it targets now.
///
/// The check reads all three through the API when it runs.
/// It never reads the event payload, because a base can change after the
/// event and a label applied after opening is missing from the `opened`
/// payload.
/// It never reads the title, body, or labels, and it ignores
/// `GITHUB_HEAD_REF`.
///
/// Without an event, or for an event that is not a pull request's, it is
/// `false`.
///
/// # Errors
///
/// Returns an error when the event names a pull request but no token is set.
/// It also returns one when `GITHUB_REPOSITORY` is not `owner/name` or GitHub
/// cannot read the pull request.
pub fn pull_request_is_version_pr() -> Result<bool> {
    let Some(number) = EventPayload::from_env()
        .ok()
        .flatten()
        .and_then(|event| event.pull_request_number())
    else {
        return Ok(false);
    };
    let token = release_env::try_env_token()?.context(
        "the version check reads the pull request and needs GITHUB_TOKEN with pull-requests: read",
    )?;
    let slug = env::var("GITHUB_REPOSITORY").unwrap_or_default();
    let repo = parse_slug(&slug)?;
    block(async move {
        let gh = client(&token)?;
        let pr = get_pull(&gh, &repo, number).await?;
        let same_repo = pr
            .head
            .as_ref()
            .and_then(|head| head.repo.as_ref())
            .and_then(|head_repo| head_repo.full_name.as_deref())
            .is_some_and(|name| name.eq_ignore_ascii_case(&slug));
        let head_ref = pr
            .head
            .as_ref()
            .and_then(|head| head.ref_.as_deref())
            .unwrap_or_default();
        let base_ref = pr
            .base
            .as_ref()
            .and_then(|base| base.ref_.as_deref())
            .unwrap_or_default();
        Ok(same_repo && head_ref == release_env::version_branch(base_ref))
    })
}

/// Who opened a pull request, and where its head branch lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullAuthor {
    /// The author's login.
    pub login: String,
    /// GitHub's user `type`: `User` for a person, `Bot` for an app.
    pub kind: String,
    /// The head branch lives outside the repository: a fork, or a branch that
    /// GitHub has dropped. Maintainers push branches to the repository itself.
    pub from_fork: bool,
}

/// The author of pull request `number`, from
/// `GET /repos/{owner}/{repo}/pulls/{number}` ([get a pull request]).
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or the request or
/// its decoding fails, for example when pull request `number` does not exist.
///
/// [get a pull request]: https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request
pub fn pull_author(token: &str, repo: &Repo, number: u64) -> Result<PullAuthor> {
    block(async {
        let gh = client(token)?;
        pull_author_with(&gh, repo, number).await
    })
}

pub(crate) async fn pull_author_with(
    gh: &GitHubClient,
    repo: &Repo,
    number: u64,
) -> Result<PullAuthor> {
    let pull = get_pull(gh, repo, number).await?;
    let user = pull
        .user
        .with_context(|| format!("pull request #{number} has no user"))?;
    let login = user
        .login
        .with_context(|| format!("pull request #{number} user has no login"))?;
    let kind = user
        .type_
        .with_context(|| format!("pull request #{number} user has no type"))?;
    let own = format!("{}/{}", repo.owner, repo.name);
    let from_fork = pull
        .head
        .and_then(|head| head.repo)
        .and_then(|head_repo| head_repo.full_name)
        .is_none_or(|full_name| !full_name.eq_ignore_ascii_case(&own));
    Ok(PullAuthor {
        login,
        kind,
        from_fork,
    })
}

/// The labels of pull request `number`, from
/// `GET /repos/{owner}/{repo}/pulls/{number}` ([get a pull request]).
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or the request or
/// its decoding fails, for example when pull request `number` does not exist.
///
/// [get a pull request]: https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request
pub fn pull_labels(token: &str, repo: &Repo, number: u64) -> Result<Vec<String>> {
    block(async {
        let gh = client(token)?;
        let pull = get_pull(&gh, repo, number).await?;
        Ok(pull
            .labels
            .unwrap_or_default()
            .into_iter()
            .filter_map(|label| label.name)
            .collect())
    })
}

/// Enables GitHub auto-merge on pull request `number` using `method`.
///
/// For [`AutoMergeMethod::MergeQueue`], returns `Ok(())` without issuing a
/// GraphQL mutation when auto-merge is already armed on the pull request.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built, the pull request
/// cannot be read, or GitHub rejects or returns an incomplete response from
/// `enablePullRequestAutoMerge`.
pub fn enable_auto_merge(
    token: &str,
    repo: &Repo,
    number: u64,
    method: AutoMergeMethod,
) -> Result<()> {
    block(async {
        let gh = client(token)?;
        enable_auto_merge_with(&gh, repo, number, method).await
    })
}

pub(crate) async fn enable_auto_merge_with(
    gh: &GitHubClient,
    repo: &Repo,
    number: u64,
    method: AutoMergeMethod,
) -> Result<()> {
    let pull = get_pull(gh, repo, number).await?;
    if matches!(method, AutoMergeMethod::MergeQueue) && pull.auto_merge.is_some() {
        return Ok(());
    }
    let node_id = pull
        .node_id
        .with_context(|| format!("pull request #{number} has no node_id"))?;
    let headline = format!("{} (#{number})", pull.title.unwrap_or_default());
    let body = pull.body.unwrap_or_default();
    let request = match method {
        AutoMergeMethod::MergeQueue => EnablePullRequestAutoMergeRequest::builder()
            .pull_request_id(&node_id)
            .build(),
        AutoMergeMethod::Squash => EnablePullRequestAutoMergeRequest::builder()
            .pull_request_id(&node_id)
            .merge_method(ForgeAutoMergeMethod::Squash)
            .commit_headline(&headline)
            .commit_body(&body)
            .build(),
    };
    gh.enable_pull_request_auto_merge(&request)
        .await
        .map(|_| ())
        .map_err(|error| {
            let is_incomplete = matches!(
                &error,
                GitHubError::Decode {
                    operation: _,
                    message: _,
                }
            );
            let context = if is_incomplete {
                format!(
                    "GitHub enablePullRequestAutoMerge returned incomplete response for pull request #{number}"
                )
            } else {
                format!("enable auto-merge on pull request #{number}")
            };
            Error::new(error).context(context)
        })
}

/// Disables GitHub auto-merge on pull request `number` when it is currently
/// armed. Returns `Ok(true)` when disabled, or `Ok(false)` when auto-merge
/// was already off (without issuing a GraphQL mutation).
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built, the pull request
/// cannot be read, or GitHub rejects or returns an incomplete response from
/// `disablePullRequestAutoMerge`.
pub fn disable_auto_merge(token: &str, repo: &Repo, number: u64) -> Result<bool> {
    block(async {
        let gh = client(token)?;
        disable_auto_merge_with(&gh, repo, number).await
    })
}

pub(crate) async fn disable_auto_merge_with(
    gh: &GitHubClient,
    repo: &Repo,
    number: u64,
) -> Result<bool> {
    let pull = get_pull(gh, repo, number).await?;
    if pull.auto_merge.is_none() {
        return Ok(false);
    }
    let node_id = pull
        .node_id
        .with_context(|| format!("pull request #{number} has no node_id"))?;
    gh.disable_pull_request_auto_merge(&node_id)
        .await
        .map(|_| true)
        .map_err(|error| {
            let is_incomplete = matches!(
                &error,
                GitHubError::Decode {
                    operation: _,
                    message: _,
                }
            );
            let context = if is_incomplete {
                format!(
                    "GitHub disablePullRequestAutoMerge returned incomplete response for pull request #{number}"
                )
            } else {
                format!("disable auto-merge on pull request #{number}")
            };
            Error::new(error).context(context)
        })
}

async fn get_pull(gh: &GitHubClient, repo: &Repo, number: u64) -> Result<ApiPullRequest> {
    let pull_number = i64::try_from(number).context("pull request number out of range")?;
    let params = PullsGetParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        pull_number,
    };
    match gh.rest().pulls_get(params).send().await {
        Ok(resp) => Ok(resp.into_value()),
        Err(error) => Err(map_rest_error(gh, "pulls_get", error).await)
            .with_context(|| format!("read pull request #{number}")),
    }
}
