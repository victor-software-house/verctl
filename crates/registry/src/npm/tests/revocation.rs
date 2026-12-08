use std::sync::{Arc, Mutex};

use rstest::rstest;
use serde_json::json;
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;
use verctl_test_support::SnapshotScope;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::npm::{NpmTokenRevocation, NpmWebSession, revoke_web_token};

#[rstest]
#[case::ok_200(200, "", NpmTokenRevocation::Revoked)]
#[case::no_content_204(204, "", NpmTokenRevocation::Revoked)]
#[case::unauthorized_401(401, r#"{"error":"expired"}"#, NpmTokenRevocation::AlreadyInvalid)]
#[case::not_found_404(404, r#"{"error":"not found"}"#, NpmTokenRevocation::AlreadyInvalid)]
#[case::method_not_allowed_405(405, "", NpmTokenRevocation::Unsupported)]
#[case::not_implemented_501(501, "", NpmTokenRevocation::Unsupported)]
#[tokio::test]
async fn mock_revoke_web_token_handles_silent_responses(
    #[case] status: u16,
    #[case] body: &str,
    #[case] expected: NpmTokenRevocation,
) {
    let server = MockServer::start().await;
    let uri = server.uri();
    let token = "tok/a+b=c";

    Mock::given(method("DELETE"))
        .and(path("/-/user/token/tok%2Fa%2Bb%3Dc"))
        .and(header("authorization", "Bearer tok/a+b=c"))
        .and(header("npm-command", "logout"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_owned()))
        .expect(1)
        .mount(&server)
        .await;

    let outcome = spawn_blocking(move || revoke_web_token(&uri, token))
        .await
        .expect("join");
    assert_eq!(outcome, expected);
}

#[rstest]
#[case::forbidden_403_json(
    403,
    r#"{"error":"cannot revoke tok_99"}"#,
    "DELETE <server>/-/user/token/<redacted> returned 403 Forbidden: cannot revoke <redacted>"
)]
#[case::too_many_requests_429(
    429,
    r#"{"error":"slow down"}"#,
    "DELETE <server>/-/user/token/<redacted> returned 429 Too Many Requests: slow down"
)]
#[case::internal_500_empty(
    500,
    "",
    "DELETE <server>/-/user/token/<redacted> returned 500 Internal Server Error"
)]
#[tokio::test]
async fn mock_revoke_web_token_redacts_failed_statuses(
    #[case] status: u16,
    #[case] body: &str,
    #[case] expected_reason: &str,
) {
    let server = MockServer::start().await;
    let uri = server.uri();
    let token = "tok_99";

    Mock::given(method("DELETE"))
        .and(path("/-/user/token/tok_99"))
        .and(header("authorization", "Bearer tok_99"))
        .and(header("npm-command", "logout"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_owned()))
        .expect(1)
        .mount(&server)
        .await;

    let req_uri = uri.clone();
    let outcome = spawn_blocking(move || revoke_web_token(&req_uri, token))
        .await
        .expect("join");
    assert_eq!(
        outcome,
        NpmTokenRevocation::Failed {
            status: Some(status),
            reason: expected_reason.replace("<server>", &uri),
        }
    );
}

#[test]
fn revoke_web_token_handles_empty_invalid_header_and_transport_error_without_leaking_token() {
    assert_eq!(
        revoke_web_token("https://registry.npmjs.org", ""),
        NpmTokenRevocation::AlreadyInvalid
    );

    let bad_header = revoke_web_token("https://registry.npmjs.org", "bad\0token");
    assert!(matches!(
        bad_header,
        NpmTokenRevocation::Failed {
            status: None,
            reason: _
        }
    ));

    let sample = "sample-session-val";
    let transport = revoke_web_token("http://127.0.0.1:1", sample);
    assert!(
        matches!(
            transport,
            NpmTokenRevocation::Failed {
                status: None,
                ref reason,
            } if !reason.contains(sample)
        ),
        "expected redacted transport Failed outcome, got {transport:?}"
    );
}

#[tokio::test]
async fn mock_web_session_revokes_only_login_tokens_and_warns_without_failing() {
    let server = MockServer::start().await;
    let uri = server.uri();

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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "minted_tok" })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/-/user/token/minted_tok"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({ "error": "boom" })))
        .expect(1)
        .mount(&server)
        .await;

    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let req_uri = uri.clone();
    spawn_blocking(move || {
        // Explicit token session must never call DELETE on drop.
        let explicit = NpmWebSession::with_token(&req_uri, "caller_tok".to_owned(), |_, _| Ok(()));
        assert_eq!(explicit.close(), NpmTokenRevocation::AlreadyInvalid);

        // Login-minted session revokes on drop and emits a warning on 500
        // without failing.
        let login_session = NpmWebSession::login(&req_uri, "dev-box", |_, _| Ok(()))
            .expect("web login")
            .with_warning_sink(move |msg| sink.lock().expect("lock").push(msg.to_owned()));
        drop(login_session);
    })
    .await
    .expect("join");

    let recorded = warnings.lock().expect("lock").join("\n");
    assert!(
        !recorded.contains("minted_tok"),
        "token leaked into warning: {recorded}"
    );
    SnapshotScope::new()
        .literal(&uri, "<server>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                recorded,
                @"could not revoke temporary npm web-login token: DELETE <server>/-/user/token/<redacted> returned 500 Internal Server Error: boom"
            );
        });
}

#[test]
fn mock_web_session_drop_inside_async_runtime_revokes_without_panicking() {
    let rt = Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    let (server, uri) = rt.block_on(async {
        let server = MockServer::start().await;
        let uri = server.uri();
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
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "async_tok" })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/-/user/token/async_tok"))
            .respond_with(ResponseTemplate::new(204))
            .expect(2)
            .mount(&server)
            .await;
        (server, uri)
    });

    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let first_sink = Arc::clone(&warnings);
    let sync_session = NpmWebSession::login(&uri, "dev-box", |_, _| Ok(()))
        .expect("sync web login")
        .with_warning_sink(move |msg| first_sink.lock().expect("lock").push(msg.to_owned()));
    assert_eq!(sync_session.close(), NpmTokenRevocation::Revoked);

    let second_sink = Arc::clone(&warnings);
    let async_session = NpmWebSession::login(&uri, "dev-box", |_, _| Ok(()))
        .expect("async web login")
        .with_warning_sink(move |msg| second_sink.lock().expect("lock").push(msg.to_owned()));

    // Dropping directly inside an active Tokio runtime delegates revocation to
    // a clean worker thread instead of nesting block_on or panicking.
    rt.block_on(async {
        drop(async_session);
    });
    drop(server);

    assert!(
        warnings.lock().expect("lock").is_empty(),
        "successful sync and async-runtime revocations must not warn"
    );
}
