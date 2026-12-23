use std::time::Duration;

use anyhow::{Context, Result};
use ctl_core::forge::github::generated::client::{
    ActionsListWorkflowRunsParams, ReposGetBranchRulesParams,
};
use ctl_core::forge::github::generated::types::PageDeploymentId;
use ctl_core::forge::github::generated::types::read::RepositoryRuleDetailed as BranchRule;
use reqwest::{Client as HttpClient, Error as HttpError, Response as HttpResponse};
use serde_json::Value;
use verctl_core::repo::Repo;

use crate::{block, client, lookup_failed, map_rest_error};

/// A workflow run that has not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ActiveRun {
    /// The run's page on GitHub.
    pub url: String,
}

/// The first run of the workflow file `workflow` at commit `sha` that has not
/// ended, from `GET /repos/{owner}/{repo}/actions/workflows/{workflow}/runs`
/// with `head_sha` ([list workflow runs]). The first 100 runs of that commit
/// are read, and the commit is checked again on each, so a server that
/// ignores the filter finds no run for another commit.
///
/// A run has not ended unless its `status` is `completed`, so a status GitHub
/// adds later, or none at all, counts as running.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or the request or
/// its decoding fails, for example when no workflow file has that name. Only
/// a lookup that GitHub gave no answer to is a
/// [`verctl_core::lookup::Unavailable`].
///
/// [list workflow runs]: https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-workflow
pub fn active_run(
    token: &str,
    repo: &Repo,
    workflow: &str,
    sha: &str,
) -> Result<Option<ActiveRun>> {
    block(async {
        let gh = client(token)?;
        let params = ActionsListWorkflowRunsParams {
            owner: repo.owner.clone(),
            repo: repo.name.clone(),
            workflow_id: PageDeploymentId::Text(Box::new(workflow.to_owned())),
            head_sha: Some(sha.to_owned()),
            per_page: Some(100),
            actor: None,
            branch: None,
            check_suite_id: None,
            created: None,
            event: None,
            exclude_pull_requests: None,
            page: None,
            status: None,
        };
        let runs = match gh.rest().actions_list_workflow_runs(params).send().await {
            Ok(resp) => resp.into_value().body,
            Err(error) => {
                let err = map_rest_error(&gh, "actions_list_workflow_runs", error).await;
                return Err(lookup_failed(err, format!("list the runs of {workflow}")));
            }
        };
        Ok(runs
            .workflow_runs
            .unwrap_or_default()
            .into_iter()
            .find(|run| {
                run.head_sha
                    .as_deref()
                    .is_some_and(|head| head.eq_ignore_ascii_case(sha))
                    && run.status.as_deref() != Some("completed")
            })
            .and_then(|run| run.html_url)
            .map(|url| ActiveRun { url }))
    })
}

/// The `type` of each rule that applies to `branch`, from
/// `GET /repos/{owner}/{repo}/rules/branches/{branch}` ([get rules for a
/// branch]). The list is empty when no rule applies.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or the request or
/// its decoding fails, including the 403 and 404 answers of a token that
/// cannot read the rules.
///
/// [get rules for a branch]: https://docs.github.com/en/rest/repos/rules#get-rules-for-a-branch
pub fn branch_rule_types(token: &str, repo: &Repo, branch: &str) -> Result<Vec<String>> {
    block(async {
        let gh = client(token)?;
        let params = ReposGetBranchRulesParams {
            owner: repo.owner.clone(),
            repo: repo.name.clone(),
            branch: branch.to_owned(),
            page: None,
            per_page: None,
        };
        let rules = match gh.rest().repos_get_branch_rules(params).send().await {
            Ok(resp) => resp.into_value(),
            Err(error) => {
                return Err(map_rest_error(&gh, "repos_get_branch_rules", error).await)
                    .with_context(|| format!("read the rules of {branch}"));
            }
        };
        Ok(rules.iter().filter_map(rule_type_name).collect())
    })
}

fn rule_type_name(rule: &BranchRule) -> Option<String> {
    let known = match rule {
        BranchRule::Creation(_) => "creation",
        BranchRule::Update(_) => "update",
        BranchRule::Deletion(_) => "deletion",
        BranchRule::RequiredLinearHistory(_) => "required_linear_history",
        BranchRule::MergeQueue(_) => "merge_queue",
        BranchRule::RequiredDeployments(_) => "required_deployments",
        BranchRule::RequiredSignatures(_) => "required_signatures",
        BranchRule::PullRequest(_) => "pull_request",
        BranchRule::RequiredStatusChecks(_) => "required_status_checks",
        BranchRule::NonFastForward(_) => "non_fast_forward",
        BranchRule::CommitMessagePattern(_) => "commit_message_pattern",
        BranchRule::CommitAuthorEmailPattern(_) => "commit_author_email_pattern",
        BranchRule::CommitterEmailPattern(_) => "committer_email_pattern",
        BranchRule::BranchNamePattern(_) => "branch_name_pattern",
        BranchRule::TagNamePattern(_) => "tag_name_pattern",
        BranchRule::Workflows(_) => "workflows",
        BranchRule::CodeScanning(_) => "code_scanning",
        BranchRule::CodeQuality(_) => "code_quality",
        BranchRule::CodeCoverage(_) => "code_coverage",
        BranchRule::CopilotCodeReview(_) => "copilot_code_review",
        BranchRule::LicenseComplianceScanning(_) => "license_compliance_scanning",
        BranchRule::FilePathRestriction(_) => "file_path_restriction",
        BranchRule::MaxFilePathLength(_) => "max_file_path_length",
        BranchRule::FileExtensionRestriction(_) => "file_extension_restriction",
        BranchRule::MaxFileSize(_) => "max_file_size",
        BranchRule::Unknown(raw) => {
            return raw.get("type").and_then(Value::as_str).map(str::to_owned);
        }
    };
    Some(known.to_owned())
}

/// Request a GitHub Actions OIDC JWT from `request_url` for `audience`, using
/// bearer `request_token`, without exposing the token or URL query string in
/// any error message.
///
/// # Errors
///
/// Returns an error when the HTTP client cannot be built, the request fails,
/// or the JSON body contains no `value` token field.
pub fn fetch_oidc_token(
    request_url: &str,
    request_token: &str,
    audience: &str,
    url_env_name: &str,
    timeout: Duration,
) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Issued {
        #[serde(rename = "value")]
        jwt: String,
    }
    block(async {
        let http = HttpClient::builder()
            .user_agent(format!("verctl/{}", env!("CARGO_PKG_VERSION")))
            .timeout(timeout)
            .build()
            .context("HTTP client")?;
        let separator = if request_url.contains('?') { '&' } else { '?' };
        let response = http
            .get(format!("{request_url}{separator}audience={audience}"))
            .bearer_auth(request_token)
            .send()
            .await
            .and_then(HttpResponse::error_for_status)
            .map_err(HttpError::without_url)
            .with_context(|| format!("request the OIDC token from {url_env_name}"))?;
        let body = response
            .bytes()
            .await
            .map_err(HttpError::without_url)
            .with_context(|| format!("read the OIDC token from {url_env_name}"))?;
        let issued: Issued = serde_json::from_slice(&body)
            .ok()
            .with_context(|| format!("the answer of {url_env_name} has no OIDC token"))?;
        Ok(issued.jwt)
    })
}
