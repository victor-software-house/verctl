use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    NAME, OWNER, PUBLISHED, TAG, crab, existing_release, missing_release, release_json, repo,
};

fn create_vendored_release() -> wiremock::MockBuilder {
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "name": TAG,
            "body": "Built from upstream.",
            "target_commitish": PUBLISHED,
            "make_latest": "false"
        })))
}

async fn vendored_release(server: &MockServer) -> anyhow::Result<String> {
    crate::ensure_vendored_release_with(
        &crab(&server.uri()),
        &repo(),
        TAG,
        "Built from upstream.",
        PUBLISHED,
    )
    .await
}

#[tokio::test]
async fn a_missing_vendored_release_is_created_and_not_made_latest() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    create_vendored_release()
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json(PUBLISHED)))
        .expect(1)
        .mount(&server)
        .await;
    let url = vendored_release(&server).await.unwrap();
    assert!(url.ends_with(&format!("/releases/tag/{TAG}")), "{url}");
}

#[tokio::test]
async fn an_existing_vendored_release_is_used_wherever_its_tag_points() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let url = vendored_release(&server).await.unwrap();
    assert!(url.contains(TAG), "{url}");
}

#[tokio::test]
async fn a_vendored_release_another_job_created_first_is_used() {
    let server = MockServer::start().await;
    missing_release().up_to_n_times(1).mount(&server).await;
    existing_release().mount(&server).await;
    create_vendored_release()
        .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
            "message": "Validation Failed",
            "errors": [{ "resource": "Release", "code": "already_exists", "field": "tag_name" }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let url = vendored_release(&server).await.unwrap();
    assert!(url.contains(TAG), "{url}");
}

#[tokio::test]
async fn a_vendored_release_retry_read_failure_surfaces_context() {
    let server = MockServer::start().await;
    missing_release().up_to_n_times(1).mount(&server).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(502).set_body_string("bad gateway"))
        .expect(1)
        .mount(&server)
        .await;
    create_vendored_release()
        .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
            "message": "Validation Failed",
            "errors": [{ "resource": "Release", "code": "already_exists", "field": "tag_name" }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let error = vendored_release(&server).await.unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"read release v1.0.0, which another job created: GitHub API `repos_get_release_by_tag` failed with HTTP 502: bad gateway"
    );
}
