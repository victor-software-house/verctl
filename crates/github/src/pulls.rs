use std::env;

use anyhow::{Context, Result};
use octocrab::Octocrab;
use octocrab::params::State;
use verctl_core::env as release_env;
use verctl_core::repo::{Repo, parse_slug};

use crate::{block, client};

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
        let crab = client(token)?;
        open_pr_with(&crab, repo, head).await
    })
}

pub(crate) async fn open_pr_with(
    crab: &Octocrab,
    repo: &Repo,
    head: &str,
) -> Result<Option<OpenPr>> {
    #[derive(serde::Deserialize)]
    struct ListedBase {
        sha: String,
    }
    #[derive(serde::Deserialize)]
    struct ListedPull {
        html_url: Option<String>,
        number: u64,
        base: ListedBase,
        body: Option<String>,
        #[serde(default)]
        auto_merge: Option<serde_json::Value>,
    }
    let route = format!(
        "/repos/{owner}/{name}/pulls?state=open&head={owner}:{head}&per_page=1",
        owner = repo.owner,
        name = repo.name,
    );
    let pulls: Vec<ListedPull> = crab
        .get(route, None::<&()>)
        .await
        .context("list pull requests")?;
    Ok(pulls.into_iter().next().and_then(|pull| {
        let url = pull.html_url?;
        Some(OpenPr {
            url,
            number: pull.number,
            base_sha: pull.base.sha,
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
        let crab = client(token)?;
        let page = crab
            .pulls(&repo.owner, &repo.name)
            .list()
            .state(State::Open)
            .head(format!("{}:{head}", repo.owner))
            .per_page(1)
            .send()
            .await
            .context("list pull requests")?;
        Ok(page.items.into_iter().next().and_then(|pr| {
            let url = pr.html_url?.to_string();
            Some(ExistingPr {
                url,
                number: pr.number,
                base_sha: pr.base.sha,
                body: pr.body,
            })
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
        let crab = client(token)?;
        let pr = crab
            .pulls(&repo.owner, &repo.name)
            .update(number)
            .title(title)
            .body(body)
            .send()
            .await
            .context("update pull request")?;
        pr.html_url
            .map(|url| url.to_string())
            .context("updated PR has no html_url")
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
        let crab = client(token)?;
        let pr = crab
            .pulls(&repo.owner, &repo.name)
            .create(title, head, base)
            .body(body)
            .send()
            .await
            .context("create pull request")?;
        let url = pr
            .html_url
            .map(|url| url.to_string())
            .context("created PR has no html_url")?;
        Ok(ExistingPr {
            url,
            number: pr.number,
            base_sha: pr.base.sha,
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
        let crab = client(token)?;
        close_pr_with(&crab, repo, number, comment).await
    })
}

pub(crate) async fn close_pr_with(
    crab: &Octocrab,
    repo: &Repo,
    number: u64,
    comment: &str,
) -> Result<String> {
    #[derive(serde::Serialize)]
    struct CommentBody<'a> {
        body: &'a str,
    }
    #[derive(serde::Serialize)]
    struct CloseState {
        state: &'static str,
    }
    #[derive(serde::Deserialize)]
    struct ClosedPull {
        html_url: Option<String>,
    }
    let comment_route = format!(
        "/repos/{owner}/{name}/issues/{number}/comments",
        owner = repo.owner,
        name = repo.name,
    );
    let _: serde_json::Value = crab
        .post(comment_route, Some(&CommentBody { body: comment }))
        .await
        .with_context(|| format!("comment on pull request #{number}"))?;
    let pull_route = format!(
        "/repos/{owner}/{name}/pulls/{number}",
        owner = repo.owner,
        name = repo.name,
    );
    let closed: ClosedPull = crab
        .patch(pull_route, Some(&CloseState { state: "closed" }))
        .await
        .with_context(|| format!("close pull request #{number}"))?;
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
    let Some(number) = release_env::EventPayload::from_env()
        .ok()
        .flatten()
        .and_then(|event| event.pull_request_number())
    else {
        return Ok(false);
    };
    let token = release_env::env_token().context(
        "the version check reads the pull request and needs GITHUB_TOKEN with pull-requests: read",
    )?;
    let slug = env::var("GITHUB_REPOSITORY").unwrap_or_default();
    let repo = parse_slug(&slug)?;
    block(async move {
        let crab = client(&token)?;
        let pr = crab
            .pulls(&repo.owner, &repo.name)
            .get(number)
            .await
            .with_context(|| format!("read pull request #{number}"))?;
        let same_repo = pr
            .head
            .repo
            .as_ref()
            .and_then(|head| head.full_name.as_deref())
            .is_some_and(|name| name.eq_ignore_ascii_case(&slug));
        Ok(same_repo && pr.head.ref_field == release_env::version_branch(&pr.base.ref_field))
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
        let crab = client(token)?;
        pull_author_with(&crab, repo, number).await
    })
}

pub(crate) async fn pull_author_with(
    crab: &Octocrab,
    repo: &Repo,
    number: u64,
) -> Result<PullAuthor> {
    #[derive(serde::Deserialize)]
    struct User {
        login: String,
        #[serde(rename = "type")]
        account_class: String,
    }
    #[derive(serde::Deserialize)]
    struct HeadRepo {
        full_name: String,
    }
    #[derive(serde::Deserialize)]
    struct Head {
        repo: Option<HeadRepo>,
    }
    #[derive(serde::Deserialize)]
    struct Pull {
        user: User,
        head: Head,
    }
    let route = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
    let pull: Pull = crab
        .get(route, None::<&()>)
        .await
        .with_context(|| format!("read pull request #{number}"))?;
    let own = format!("{}/{}", repo.owner, repo.name);
    Ok(PullAuthor {
        login: pull.user.login,
        kind: pull.user.account_class,
        from_fork: pull
            .head
            .repo
            .is_none_or(|head| !head.full_name.eq_ignore_ascii_case(&own)),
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
    #[derive(serde::Deserialize)]
    struct Label {
        name: String,
    }
    #[derive(serde::Deserialize)]
    struct Pull {
        labels: Vec<Label>,
    }
    block(async {
        let crab = client(token)?;
        let pull: Pull = crab
            .get(
                format!(
                    "/repos/{owner}/{name}/pulls/{number}",
                    owner = repo.owner,
                    name = repo.name
                ),
                None::<&()>,
            )
            .await
            .with_context(|| format!("read pull request #{number}"))?;
        Ok(pull.labels.into_iter().map(|label| label.name).collect())
    })
}

const ENABLE_AUTO_MERGE_QUEUE: &str = "mutation($pullRequestId: ID!) { enablePullRequestAutoMerge(input: { pullRequestId: $pullRequestId }) { pullRequest { autoMergeRequest { enabledAt } } } }";
const ENABLE_AUTO_MERGE_SQUASH: &str = "mutation($pullRequestId: ID!, $commitHeadline: String!, $commitBody: String!) { enablePullRequestAutoMerge(input: { pullRequestId: $pullRequestId, mergeMethod: SQUASH, commitHeadline: $commitHeadline, commitBody: $commitBody }) { pullRequest { autoMergeRequest { enabledAt } } } }";
const DISABLE_AUTO_MERGE: &str = "mutation($pullRequestId: ID!) { disablePullRequestAutoMerge(input: { pullRequestId: $pullRequestId }) { pullRequest { id } } }";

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
        let crab = client(token)?;
        enable_auto_merge_with(&crab, repo, number, method).await
    })
}

pub(crate) async fn enable_auto_merge_with(
    crab: &Octocrab,
    repo: &Repo,
    number: u64,
    method: AutoMergeMethod,
) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct PullAutoMerge {
        node_id: String,
        title: String,
        body: Option<String>,
        #[serde(default)]
        auto_merge: Option<serde_json::Value>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct AutoMergeRequest {
        enabled_at: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PullAutoMergeNode {
        auto_merge_request: Option<AutoMergeRequest>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct EnableAutoMergePayload {
        pull_request: Option<PullAutoMergeNode>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct EnableAutoMergeBody {
        enable_pull_request_auto_merge: Option<EnableAutoMergePayload>,
    }
    let route = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
    let pull: PullAutoMerge = crab
        .get(route, None::<&()>)
        .await
        .with_context(|| format!("read pull request #{number}"))?;
    if matches!(method, AutoMergeMethod::MergeQueue) && pull.auto_merge.is_some() {
        return Ok(());
    }
    let request = match method {
        AutoMergeMethod::MergeQueue => serde_json::json!({
            "query": ENABLE_AUTO_MERGE_QUEUE,
            "variables": {
                "pullRequestId": pull.node_id,
            }
        }),
        AutoMergeMethod::Squash => serde_json::json!({
            "query": ENABLE_AUTO_MERGE_SQUASH,
            "variables": {
                "pullRequestId": pull.node_id,
                "commitHeadline": format!("{} (#{number})", pull.title),
                "commitBody": pull.body.unwrap_or_default(),
            }
        }),
    };
    let response: EnableAutoMergeBody = crab
        .graphql(&request)
        .await
        .with_context(|| format!("enable auto-merge on pull request #{number}"))?;
    let armed = response
        .enable_pull_request_auto_merge
        .and_then(|payload| payload.pull_request)
        .and_then(|node| node.auto_merge_request)
        .and_then(|auto| auto.enabled_at);
    armed
        .map(|_| ())
        .with_context(|| format!("GitHub enablePullRequestAutoMerge returned incomplete response for pull request #{number}"))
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
        let crab = client(token)?;
        disable_auto_merge_with(&crab, repo, number).await
    })
}

pub(crate) async fn disable_auto_merge_with(
    crab: &Octocrab,
    repo: &Repo,
    number: u64,
) -> Result<bool> {
    #[derive(serde::Deserialize)]
    struct PullNode {
        node_id: String,
        #[serde(default)]
        auto_merge: Option<serde_json::Value>,
    }
    #[derive(serde::Deserialize)]
    struct PullIdNode {
        id: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DisableAutoMergePayload {
        pull_request: Option<PullIdNode>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DisableAutoMergeBody {
        disable_pull_request_auto_merge: Option<DisableAutoMergePayload>,
    }
    let route = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
    let pull: PullNode = crab
        .get(route, None::<&()>)
        .await
        .with_context(|| format!("read pull request #{number}"))?;
    if pull.auto_merge.is_none() {
        return Ok(false);
    }
    let request = serde_json::json!({
        "query": DISABLE_AUTO_MERGE,
        "variables": {
            "pullRequestId": pull.node_id,
        }
    });
    let response: DisableAutoMergeBody = crab
        .graphql(&request)
        .await
        .with_context(|| format!("disable auto-merge on pull request #{number}"))?;
    let disarmed = response
        .disable_pull_request_auto_merge
        .and_then(|payload| payload.pull_request)
        .and_then(|node| node.id);
    disarmed
        .map(|_| true)
        .with_context(|| format!("GitHub disablePullRequestAutoMerge returned incomplete response for pull request #{number}"))
}
