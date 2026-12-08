use std::time::Duration;

use indoc::indoc;
use reqwest::header::{HeaderMap, HeaderValue, WWW_AUTHENTICATE};
use serde_json::json;
use tokio::task::spawn_blocking;
use verctl_test_support::{SnapshotScope, Suite};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::make_npm_tarball;
use crate::npm::{
    GITHUB_TRUST_PUBLISH, GithubTrustedPublisher, NpmPublishOutcome, NpmTrustEnsure,
    NpmTrustOutcome, NpmWebSession, WebAuthUrls, extract_otp_challenge, inspect_packed_tarball,
    is_otp_challenge, npm_create_github_trust, npm_create_github_trust_checked, npm_list_trust,
    npm_list_trust_checked, poll_web_token, request_login_urls,
};

#[test]
fn otp_challenge_detection_supports_headers_and_both_url_shapes() {
    let mut headers = HeaderMap::new();
    headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer otp"));
    assert!(is_otp_challenge(&headers, ""), "www-authenticate otp");
    assert!(
        is_otp_challenge(&HeaderMap::new(), "requires a one-time password"),
        "body fallback"
    );

    let body = indoc! {r#"
        {
          "authUrl": "https://www.npmjs.com/auth/cli/123",
          "doneUrl": "https://registry.npmjs.org/-/v1/done?authId=123"
        }
    "#};
    let urls = extract_otp_challenge(body, "http://127.0.0.1:9000").unwrap();
    assert_eq!(
        urls,
        WebAuthUrls {
            login: "https://www.npmjs.com/auth/cli/123".to_owned(),
            done: "http://127.0.0.1:9000/-/v1/done?authId=123".to_owned(),
        },
        "extracted and rewritten OTP challenge URLs"
    );
}

#[tokio::test]
async fn mock_trust_api_and_web_auth_login() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .and(header("npm-auth-type", "web"))
        .and(header("npm-command", "trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "type": "github",
                "claims": {
                    "repository": "acme/web",
                    "workflow_ref": { "file": "release.yml" }
                },
                "permissions": [GITHUB_TRUST_PUBLISH]
            }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .and(header("npm-auth-type", "web"))
        .and(header("npm-command", "trust"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/v1/login"))
        .and(header("npm-auth-type", "web"))
        .and(header("npm-command", "login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "loginUrl": "https://www.npmjs.com/login/cli/abc",
            "doneUrl": "https://registry.npmjs.org/-/v1/done?sessionId=abc"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "token": "npm_web_session_tok"
        })))
        .mount(&server)
        .await;

    let target = GithubTrustedPublisher {
        repository: "acme/web".to_owned(),
        workflow: "release.yml".to_owned(),
        environment: None,
    };
    let (listed, web_tok) = spawn_blocking(move || {
        let listed = npm_list_trust(&uri, "@acme/web", "web-token", None)?;
        npm_create_github_trust(&uri, "@acme/web", "web-token", &target, None)?;
        let urls = request_login_urls(&uri, "dev-box")?;
        let tok = poll_web_token(&urls.done, Duration::from_millis(5), Duration::from_secs(2))?;
        Ok::<_, anyhow::Error>((listed, tok))
    })
    .await
    .expect("join")
    .expect("trust and web login");

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].repository, "acme/web");
    assert_eq!(web_tok, "npm_web_session_tok");
}

#[tokio::test]
async fn mock_web_auth_poll_retries_202_and_times_out_cleanly() {
    let server = MockServer::start().await;
    let done_url = format!("{}/-/v1/done?sessionId=poll", server.uri());

    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(202).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "ok_tok" })))
        .mount(&server)
        .await;

    let timeout_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(202).insert_header("retry-after", "0"))
        .mount(&timeout_server)
        .await;
    let slow_done = format!("{}/-/v1/done?sessionId=slow", timeout_server.uri());

    let (tok, bad, timed_out) = spawn_blocking(move || {
        let tok = poll_web_token(&done_url, Duration::from_millis(5), Duration::from_secs(2))
            .expect("polled token after 202");
        let bad = poll_web_token(
            "ftp://example.com/done",
            Duration::from_millis(1),
            Duration::from_millis(5),
        )
        .expect_err("non-http doneUrl");
        let timed_out = poll_web_token(
            &slow_done,
            Duration::from_millis(5),
            Duration::from_millis(20),
        )
        .expect_err("timeout error");
        (tok, bad, timed_out)
    })
    .await
    .expect("join");

    assert_eq!(tok, "ok_tok");
    insta::assert_snapshot!(
        format!("{bad:#}"),
        @r#"doneUrl must be HTTP(S): "ftp://example.com/done""#
    );
    insta::assert_snapshot!(
        format!("{timed_out:#}"),
        @"npm web auth timed out after 0s"
    );
}

async fn mount_otp_session_mocks(server: &MockServer, uri: &str) {
    let done_pub = format!("{uri}/-/v1/done?otp=pub");
    let done_trust = format!("{uri}/-/v1/done?otp=trust");
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({
                    "authUrl": format!("{uri}/auth/otp-pub"),
                    "doneUrl": done_pub,
                })),
        )
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .and(query_param("otp", "pub"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "otp_pub" })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .and(query_param("otp", "trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "otp_trust" })))
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .and(header("npm-otp", "otp_pub"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "ok": true })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .and(header("npm-otp", "otp_trust"))
        .respond_with(ResponseTemplate::new(201))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({
                    "authUrl": format!("{uri}/auth/otp-trust"),
                    "doneUrl": done_trust,
                })),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn mock_web_session_handles_otp_publish_and_trust() {
    let server = MockServer::start().await;
    let uri = server.uri();
    mount_otp_session_mocks(&server, &uri).await;

    let suite = Suite::new("registry-npm-session");
    let dir = suite.scenario("otp-session");
    let tarball = make_npm_tarball(
        dir.path(),
        "web-1.0.0.tgz",
        &[("package.json", r#"{"name":"@acme/web","version":"1.0.0"}"#)],
    );
    let packed = inspect_packed_tarball(&tarball, "@acme/web", "1.0.0", "public", &uri, "latest")
        .expect("inspect");

    let (pub_res, trust_res, opened) = spawn_blocking(move || {
        let mut opened_urls = Vec::new();
        let mut session = NpmWebSession::with_token(&uri, "sess_tok".to_owned(), |purpose, url| {
            opened_urls.push((purpose.to_owned(), url.to_owned()));
            Ok(())
        })
        .with_timing(Duration::from_millis(5), Duration::from_secs(2), |_| {});
        let pub_out = session.publish(&packed)?;
        let trust_out = session.ensure_github_trust(
            "@acme/web",
            &GithubTrustedPublisher {
                repository: "acme/web".to_owned(),
                workflow: "release.yml".to_owned(),
                environment: None,
            },
        )?;
        drop(session);
        Ok::<_, anyhow::Error>((pub_out, trust_out, opened_urls))
    })
    .await
    .expect("join")
    .expect("session flow");

    assert_eq!(pub_res, NpmPublishOutcome::Published);
    assert_eq!(trust_res, NpmTrustEnsure::Created);
    assert_eq!(opened.len(), 2);
    assert!(opened[0].1.ends_with("/auth/otp-pub"));
    assert!(opened[1].1.ends_with("/auth/otp-trust"));
    let requests = server.received_requests().await.expect("recorded requests");
    let trust_get = requests
        .iter()
        .find(|req| req.method == "GET" && req.url.path() == "/-/package/@acme%2fweb/trust")
        .expect("GET /trust recorded");
    assert!(
        !trust_get.headers.contains_key("npm-otp"),
        "GET /trust must not reuse the consumed publish OTP"
    );
}

#[tokio::test]
async fn mock_trust_checked_handles_otp_rate_limit_and_session_login() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2flimit/trust"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "3"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fotp/trust"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({
                    "authUrl": format!("{uri}/otp"),
                    "doneUrl": format!("{uri}/done"),
                })),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/v1/login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "loginUrl": format!("{uri}/login"),
            "doneUrl": format!("{uri}/done"),
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "web_tok" })))
        .mount(&server)
        .await;

    let target = GithubTrustedPublisher {
        repository: "acme/repo".to_owned(),
        workflow: "release.yml".to_owned(),
        environment: None,
    };
    let (rl, otp, wrapper_err, tok, dbg) = spawn_blocking(move || {
        let rl = npm_list_trust_checked(&uri, "@acme/limit", "tok", None).expect("checked 429");
        let otp = npm_create_github_trust_checked(&uri, "@acme/otp", "tok", &target, None)
            .expect("checked 401");
        let wrapper_err = npm_create_github_trust(&uri, "@acme/otp", "tok", &target, None)
            .expect_err("wrapper rejects 401");
        let session = NpmWebSession::login(&uri, "test-host", |_, _| Ok(())).expect("web login");
        let dbg = format!("{session:?}");
        (rl, otp, wrapper_err, session.token().to_owned(), dbg)
    })
    .await
    .expect("join");

    assert!(matches!(rl, NpmTrustOutcome::RateLimited(Some(_))));
    assert!(matches!(otp, NpmTrustOutcome::OtpRequired(_)));
    insta::assert_snapshot!(
        format!("{wrapper_err:#}"),
        @"npm trust create for @acme/otp failed: 401 OTP required"
    );
    assert_eq!(tok, "web_tok");
    assert_eq!(dbg.find("web_tok"), None, "Debug must redact token");
}

#[tokio::test]
async fn mock_poll_web_token_retry_after_and_trust_create_error_details() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/done-202"))
        .respond_with(ResponseTemplate::new(202).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/done-202"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/done-202"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "web_tok" })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fno-url/trust"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({ "error": "otp required" })),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fbypass/trust"))
        .respond_with(
            ResponseTemplate::new(403).set_body_json(json!({ "error": "token bypasses 2FA" })),
        )
        .mount(&server)
        .await;

    let target = GithubTrustedPublisher {
        repository: "acme/repo".to_owned(),
        workflow: "release.yml".to_owned(),
        environment: None,
    };
    let req_uri = uri.clone();
    let (token, summary) = spawn_blocking(move || {
        let done_url = format!("{req_uri}/done-202");
        let token = poll_web_token(&done_url, Duration::from_millis(10), Duration::from_secs(5))
            .expect("poll after 202 + empty 200");
        let missing_url =
            npm_create_github_trust_checked(&req_uri, "@acme/no-url", "tok", &target, None)
                .unwrap_err();
        let forbidden =
            npm_create_github_trust_checked(&req_uri, "@acme/bypass", "tok", &target, None)
                .unwrap_err();
        let summary = [missing_url, forbidden]
            .iter()
            .map(|err| format!("{err:#}"))
            .collect::<Vec<_>>()
            .join("\n");
        (token, summary)
    })
    .await
    .expect("join");

    assert_eq!(token, "web_tok");
    SnapshotScope::new().omit_expression().bind(|| {
        insta::assert_snapshot!(summary, @r#"
        npm trust create for @acme/no-url requires 2FA OTP without challenge URL: otp required
        npm trust create for @acme/bypass failed: 403 Forbidden: token bypasses 2FA
        "#);
    });
}
