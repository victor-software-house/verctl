use std::time::Duration;

use serde_json::json;
use tokio::task::spawn_blocking;
use verctl_test_support::{SnapshotScope, Suite};
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::make_npm_tarball;
use crate::npm::{NpmPublishOutcome, NpmWebSession, inspect_packed_tarball, npm_publish};
use crate::{CRATES_IO_INDEX, Check, wait_listed_with_token};

#[tokio::test]
async fn mock_publish_scopes_web_auth_header_to_interactive_sessions() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("PUT"))
        .and(path("/@acme%2fci"))
        .and(header("npm-command", "publish"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .and(header("npm-auth-type", "web"))
        .and(header("npm-command", "publish"))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({ "success": true })))
        .expect(1)
        .mount(&server)
        .await;

    let suite = Suite::new("registry-npm-auth-header-scope");
    let dir = suite.scenario("headers");
    let ci_tar = make_npm_tarball(
        dir.path(),
        "ci.tgz",
        &[("package.json", r#"{"name":"@acme/ci","version":"1.0.0"}"#)],
    );
    let web_tar = make_npm_tarball(
        dir.path(),
        "web.tgz",
        &[("package.json", r#"{"name":"@acme/web","version":"1.0.0"}"#)],
    );
    let ci_packed =
        inspect_packed_tarball(&ci_tar, "@acme/ci", "1.0.0", "public", &uri, "latest").unwrap();
    let web_packed =
        inspect_packed_tarball(&web_tar, "@acme/web", "1.0.0", "public", &uri, "latest").unwrap();

    let req_uri = uri.clone();
    spawn_blocking(move || {
        let ci_outcome = npm_publish(&req_uri, "oidc_tok", &ci_packed, None).expect("ci publish");
        assert_eq!(ci_outcome, NpmPublishOutcome::Published);
        let mut session = NpmWebSession::with_token(&req_uri, "web_tok".to_owned(), |_, _| Ok(()));
        let web_outcome = session.publish(&web_packed).expect("web publish");
        assert_eq!(web_outcome, NpmPublishOutcome::Published);
    })
    .await
    .expect("join");

    let requests = server.received_requests().await.expect("recorded requests");
    let ci_req = requests
        .iter()
        .find(|req| req.url.path() == "/@acme%2fci")
        .expect("ci PUT recorded");
    assert!(
        !ci_req.headers.contains_key("npm-auth-type"),
        "non-interactive npm_publish must omit npm-auth-type"
    );
}

#[tokio::test]
async fn mock_wait_listed_fails_fast_on_terminal_npm_lifecycle_states() {
    let server = MockServer::start().await;
    let uri = server.uri();

    for lifecycle in ["blocked", "deleted", "staged"] {
        Mock::given(method("GET"))
            .and(path(format!("/@acme%2f{lifecycle}")))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/-/package/@acme%2f{lifecycle}/version/0.0.1/status"
            )))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": lifecycle })))
            .mount(&server)
            .await;
    }

    let req_uri = uri.clone();
    let summary = spawn_blocking(move || {
        let delays = [Duration::ZERO, Duration::from_secs(60)];
        ["blocked", "deleted", "staged"]
            .into_iter()
            .map(|lifecycle| {
                let name = format!("@acme/{lifecycle}");
                let coord = format!("{name}@0.0.1");
                let check = Check::Npm {
                    registry: req_uri.clone(),
                    name,
                };
                let err = wait_listed_with_token(
                    &check,
                    CRATES_IO_INDEX,
                    &coord,
                    "0.0.1",
                    &[],
                    Some("tok"),
                    &delays,
                )
                .unwrap_err();
                format!("{err:#}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
    .await
    .expect("join");

    SnapshotScope::new().omit_expression().bind(|| {
        insta::assert_snapshot!(summary, @r#"
        @acme/blocked@0.0.1: npm registry blocked version 0.0.1 during validation
        @acme/deleted@0.0.1: npm registry reports version 0.0.1 was deleted
        @acme/staged@0.0.1: npm registry staged version 0.0.1 for manual approval; approve it before finalizing the release
        "#);
    });
}

#[tokio::test]
async fn mock_wait_listed_continues_past_validating_until_packument_appears() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/@acme%2fvalidating"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fvalidating/version/0.0.1/status"))
        .and(header_exists("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "validating" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/@acme%2fvalidating"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "0.0.1": {} }
        })))
        .mount(&server)
        .await;

    spawn_blocking(move || {
        let check = Check::Npm {
            registry: uri,
            name: "@acme/validating".to_owned(),
        };
        let delays = [Duration::ZERO, Duration::ZERO];
        wait_listed_with_token(
            &check,
            CRATES_IO_INDEX,
            "@acme/validating@0.0.1",
            "0.0.1",
            &[],
            Some("tok"),
            &delays,
        )
    })
    .await
    .expect("join")
    .expect("packument becomes ready after validating");
}
