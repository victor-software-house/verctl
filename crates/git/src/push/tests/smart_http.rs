use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tokio::task;
use verctl_test_support::{GitScenario, Suite};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::super::{Sideband, parse_receive_status, push_branch};
use super::{commit_cargo_change, info_refs_body, pkt, push_via_blocking, sideband_response};
use crate::commit::{absolute_workdir, write_commit_on_branch};
use crate::discover;

#[tokio::test]
async fn smart_http_push_discovers_refs_and_posts_pack_v2() {
    let suite = Suite::new("git-smart-http");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let base_sha = built.sha("base").to_owned();
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let new_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore(release): version packages",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("commit oid");
    let new_hex = new_oid.to_string();

    let token = "ghs_secret_smart_http_token_99";
    let expected_auth = format!(
        "Basic {}",
        STANDARD.encode(format!("x-access-token:{token}"))
    );
    let server = MockServer::start().await;

    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .and(matchers::query_param("service", "git-receive-pack"))
        .and(matchers::header("authorization", expected_auth.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(info_refs_body(
            &[(&base_sha, "refs/heads/main")],
            "report-status side-band-64k",
        )))
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/owner/repo.git/git-receive-pack"))
        .and(matchers::header("authorization", expected_auth.as_str()))
        .and(matchers::header(
            "content-type",
            "application/x-git-receive-pack-request",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(sideband_response(
            Some("updating branch"),
            &["unpack ok", "ok refs/heads/verctl/release/main"],
        )))
        .mount(&server)
        .await;

    let repo_path = built.path().to_path_buf();
    let url = format!("{}/owner/repo.git", server.uri());
    let push_url = url.clone();
    task::spawn_blocking(move || {
        let repo = discover(&repo_path)?;
        push_branch(&repo, &push_url, "verctl/release/main", new_oid, token)
    })
    .await
    .unwrap()
    .expect("smart HTTP push succeeded");

    let requests = server.received_requests().await.unwrap();
    let post = requests
        .iter()
        .find(|req| req.method == "POST")
        .expect("POST request recorded");
    let expected_cmd = format!(
        "0000000000000000000000000000000000000000 {new_hex} refs/heads/verctl/release/main\0"
    );
    assert!(
        post.body
            .windows(expected_cmd.len())
            .any(|window| window == expected_cmd.as_bytes()),
        "missing receive-pack ref command"
    );
    assert!(
        post.body.windows(4).any(|window| window == b"PACK"),
        "missing PACK v2 payload"
    );
}

#[test]
fn receive_status_reports_rejections_and_redacts_token() {
    let token = "ghs_secret_smart_http_token_99";
    let rejected = sideband_response(
        Some("protected branch"),
        &[
            "unpack ok",
            "ng refs/heads/verctl/release/main pre-receive hook declined",
        ],
    );
    let err = parse_receive_status(
        &rejected,
        "refs/heads/verctl/release/main",
        Sideband::Enabled,
        token,
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "git push rejected refs/heads/verctl/release/main pre-receive hook declined (remote: protected branch)"
    );

    let mut band3 = vec![3_u8];
    band3.extend_from_slice(format!("fatal: denied {token}").as_bytes());
    let mut fatal_body = pkt(&band3);
    fatal_body.extend_from_slice(b"0000");
    let err = parse_receive_status(
        &fatal_body,
        "refs/heads/verctl/release/main",
        Sideband::Enabled,
        token,
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "git push remote error: fatal: denied <redacted>"
    );
}

#[tokio::test]
async fn smart_http_push_updates_existing_branch_and_skips_noop() {
    let suite = Suite::new("git-smart-http-update");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let base_sha = built.sha("base").to_owned();
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    let new_oid = commit_cargo_change(built.path(), "chore(release): version packages").unwrap();
    let new_hex = new_oid.to_string();
    let token = "ghs_secret_update_token_42";

    let update_server = MockServer::start().await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(info_refs_body(
            &[(&base_sha, "refs/heads/verctl/release/main")],
            "report-status side-band-64k",
        )))
        .mount(&update_server)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/owner/repo.git/git-receive-pack"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(sideband_response(
            None,
            &["unpack ok", "ok refs/heads/verctl/release/main"],
        )))
        .mount(&update_server)
        .await;

    push_via_blocking(built.path(), &update_server, new_oid, token)
        .await
        .expect("update push succeeded");

    let requests = update_server.received_requests().await.unwrap();
    let post = requests
        .iter()
        .find(|req| req.method == "POST")
        .expect("POST request recorded");
    let expected_cmd = format!("{base_sha} {new_hex} refs/heads/verctl/release/main\0");
    assert!(
        post.body
            .windows(expected_cmd.len())
            .any(|window| window == expected_cmd.as_bytes()),
        "existing branch update must send old_oid -> new_oid command"
    );

    let noop_server = MockServer::start().await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(info_refs_body(
            &[(&new_hex, "refs/heads/verctl/release/main")],
            "report-status side-band-64k",
        )))
        .mount(&noop_server)
        .await;

    push_via_blocking(built.path(), &noop_server, new_oid, token)
        .await
        .expect("noop push succeeded");

    let noop_requests = noop_server.received_requests().await.unwrap();
    let post_count = noop_requests
        .iter()
        .filter(|req| req.method == "POST")
        .count();
    assert_eq!(post_count, 0, "noop push must not POST git-receive-pack");
    assert_eq!(
        noop_requests.len(),
        1,
        "noop push should only GET info/refs"
    );
}

#[tokio::test]
async fn smart_http_push_handles_non_sideband_and_http_errors_with_redaction() {
    let suite = Suite::new("git-smart-http-errors");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let base_sha = built.sha("base").to_owned();
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    let new_oid = commit_cargo_change(built.path(), "chore(release): version packages").unwrap();
    let token = "ghs_secret_error_token_77";

    let mut plain_status = Vec::new();
    plain_status.extend_from_slice(&pkt(b"unpack ok\n"));
    plain_status.extend_from_slice(&pkt(b"ok refs/heads/verctl/release/main\n"));
    plain_status.extend_from_slice(b"0000");

    let plain_server = MockServer::start().await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(info_refs_body(
            &[(&base_sha, "refs/heads/main")],
            "report-status",
        )))
        .mount(&plain_server)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/owner/repo.git/git-receive-pack"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(plain_status))
        .mount(&plain_server)
        .await;

    push_via_blocking(built.path(), &plain_server, new_oid, token)
        .await
        .expect("non-sideband push succeeded");

    let unauthorized_server = MockServer::start().await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .respond_with(
            ResponseTemplate::new(401).set_body_string(format!("unauthorized for {token}\n")),
        )
        .mount(&unauthorized_server)
        .await;

    let err = push_via_blocking(built.path(), &unauthorized_server, new_oid, token)
        .await
        .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "git push ref discovery failed (HTTP 401): unauthorized for <redacted>"
    );

    let failed_receive_server = MockServer::start().await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(info_refs_body(
            &[(&base_sha, "refs/heads/main")],
            "report-status",
        )))
        .mount(&failed_receive_server)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/owner/repo.git/git-receive-pack"))
        .respond_with(
            ResponseTemplate::new(500).set_body_string(format!("server rejected {token}")),
        )
        .mount(&failed_receive_server)
        .await;

    let err = push_via_blocking(built.path(), &failed_receive_server, new_oid, token)
        .await
        .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "git push rejected by server (HTTP 500): server rejected <redacted>"
    );
}
