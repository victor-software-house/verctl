use serde_json::json;
use verctl_core::env::version_branch;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::{NAME, OWNER, crab, repo};
use crate::{AutoMergeMethod, disable_auto_merge_with, enable_auto_merge_with, open_pr_with};

fn graphql_body(request: &Request) -> serde_json::Value {
    serde_json::from_slice(&request.body).expect("valid GraphQL JSON payload")
}

#[tokio::test]
async fn open_pr_reports_auto_merge_state() {
    let server = MockServer::start().await;
    let branch = version_branch("main");
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls")))
        .and(query_param("state", "open"))
        .and(query_param("head", format!("{OWNER}:{branch}")))
        .and(query_param("per_page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "number": 42,
            "html_url": "https://github.com/acme/demo/pull/42",
            "base": { "sha": "abc123" },
            "body": "Notes",
            "auto_merge": { "enabled_by": { "login": "bot" } }
        }])))
        .expect(1)
        .mount(&server)
        .await;
    let found = open_pr_with(&crab(&server.uri()), &repo(), &branch)
        .await
        .unwrap()
        .expect("open pr");
    assert_eq!(found.number, 42);
    assert_eq!(found.base_sha, "abc123");
    assert!(found.auto_merge_enabled);
}

#[tokio::test]
async fn enable_auto_merge_queue_omits_squash_fields() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .and(header("x-github-api-version", "2026-03-10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "title": "chore(release): version packages",
            "body": "Release body",
            "auto_merge": null
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|request: &Request| {
            let body = graphql_body(request);
            let query = body["query"].as_str().unwrap_or_default();
            let input = &body["variables"]["input"];
            query.contains("enablePullRequestAutoMerge")
                && input["pullRequestId"] == "PR_node_42"
                && input.get("mergeMethod").is_none()
                && input.get("commitHeadline").is_none()
                && input.get("commitBody").is_none()
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "enablePullRequestAutoMerge": {
                    "pullRequest": {
                        "autoMergeRequest": {
                            "enabledAt": "2026-12-19T00:00:00Z"
                        }
                    }
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    enable_auto_merge_with(
        &crab(&server.uri()),
        &repo(),
        42,
        AutoMergeMethod::MergeQueue,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn enable_auto_merge_queue_skips_when_already_armed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "title": "chore(release): version packages",
            "body": "Release body",
            "auto_merge": { "merge_method": "merge" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    enable_auto_merge_with(
        &crab(&server.uri()),
        &repo(),
        42,
        AutoMergeMethod::MergeQueue,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn enable_auto_merge_squash_uses_pr_title_and_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "title": "chore(release): version packages",
            "body": "Release body",
            "auto_merge": null
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|request: &Request| {
            let body = graphql_body(request);
            let query = body["query"].as_str().unwrap_or_default();
            let input = &body["variables"]["input"];
            query.contains("enablePullRequestAutoMerge")
                && input["pullRequestId"] == "PR_node_42"
                && input["mergeMethod"] == "SQUASH"
                && input["commitHeadline"] == "chore(release): version packages (#42)"
                && input["commitBody"] == "Release body"
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "enablePullRequestAutoMerge": {
                    "pullRequest": {
                        "autoMergeRequest": {
                            "enabledAt": "2026-12-19T00:00:00Z"
                        }
                    }
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    enable_auto_merge_with(&crab(&server.uri()), &repo(), 42, AutoMergeMethod::Squash)
        .await
        .unwrap();
}

#[tokio::test]
async fn enable_auto_merge_rejects_partial_graphql_response() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "title": "chore(release): version packages",
            "body": null,
            "auto_merge": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "enablePullRequestAutoMerge": null }
        })))
        .mount(&server)
        .await;
    let error = enable_auto_merge_with(&crab(&server.uri()), &repo(), 42, AutoMergeMethod::Squash)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("incomplete response"),
        "{error:#}"
    );
}

#[tokio::test]
async fn disable_auto_merge_skips_when_already_off() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "auto_merge": null
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let disabled = disable_auto_merge_with(&crab(&server.uri()), &repo(), 42)
        .await
        .unwrap();
    assert!(!disabled);
}

#[tokio::test]
async fn disable_auto_merge_disarms_armed_pr() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "auto_merge": { "merge_method": "merge" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|request: &Request| {
            let body = graphql_body(request);
            let query = body["query"].as_str().unwrap_or_default();
            let input = &body["variables"]["input"];
            query.contains("disablePullRequestAutoMerge") && input["pullRequestId"] == "PR_node_42"
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "disablePullRequestAutoMerge": {
                    "pullRequest": { "id": "PR_node_42" }
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let disabled = disable_auto_merge_with(&crab(&server.uri()), &repo(), 42)
        .await
        .unwrap();
    assert!(disabled);
}

#[tokio::test]
async fn disable_auto_merge_rejects_partial_graphql_response() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "auto_merge": { "merge_method": "merge" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "disablePullRequestAutoMerge": null }
        })))
        .mount(&server)
        .await;
    let error = disable_auto_merge_with(&crab(&server.uri()), &repo(), 42)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("incomplete response"),
        "{error:#}"
    );
}

#[tokio::test]
async fn pull_request_api_errors_surface_context() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls")))
        .respond_with(ResponseTemplate::new(500).set_body_string("list boom"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(502).set_body_string("get boom"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/issues/42/comments")))
        .respond_with(ResponseTemplate::new(500).set_body_string("comment boom"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/issues/42/comments")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 1})))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .respond_with(ResponseTemplate::new(500).set_body_string("close boom"))
        .mount(&server)
        .await;

    let gh = crab(&server.uri());
    let repo = repo();

    let list_err = open_pr_with(&gh, &repo, &version_branch("main"))
        .await
        .unwrap_err();
    insta::assert_snapshot!(
        format!("{list_err:#}"),
        @"list pull requests: GitHub API `pulls_list` failed with HTTP 500: list boom"
    );

    let read_err = crate::pull_author_with(&gh, &repo, 42).await.unwrap_err();
    insta::assert_snapshot!(
        format!("{read_err:#}"),
        @"read pull request #42: GitHub API `pulls_get` failed with HTTP 502: get boom"
    );

    let comment_err = crate::close_pr_with(&gh, &repo, 42, "closing")
        .await
        .unwrap_err();
    insta::assert_snapshot!(
        format!("{comment_err:#}"),
        @"comment on pull request #42: GitHub API `issues_create_comment` failed with HTTP 500: comment boom"
    );

    let close_err = crate::close_pr_with(&gh, &repo, 42, "closing")
        .await
        .unwrap_err();
    insta::assert_snapshot!(
        format!("{close_err:#}"),
        @"close pull request #42: GitHub API `pulls_update` failed with HTTP 500: close boom"
    );
}
