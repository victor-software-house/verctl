use std::path::Path;

use anyhow::{Context, Result};
use tokio::task;
use verctl_test_support::{GitScenario, Suite};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use crate::{
    commit::{absolute_workdir, push_branch, write_commit_on_branch},
    discover,
};

fn pkt(line: &[u8]) -> Vec<u8> {
    let total = line.len() + 4;
    let mut out = format!("{total:04x}").into_bytes();
    out.extend_from_slice(line);
    out
}

fn info_refs_body(refs: &[(&str, &str)], caps: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&pkt(b"# service=git-receive-pack\n"));
    body.extend_from_slice(b"0000");
    for (index, (oid, name)) in refs.iter().enumerate() {
        let line = if index == 0 {
            format!("{oid} {name}\0{caps}\n")
        } else {
            format!("{oid} {name}\n")
        };
        body.extend_from_slice(&pkt(line.as_bytes()));
    }
    body.extend_from_slice(b"0000");
    body
}

fn sideband_response(band2_msg: Option<&str>, status_lines: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    if let Some(msg) = band2_msg {
        let mut payload = vec![2_u8];
        payload.extend_from_slice(msg.as_bytes());
        body.extend_from_slice(&pkt(&payload));
    }
    let mut inner = Vec::new();
    for line in status_lines {
        inner.extend_from_slice(&pkt(format!("{line}\n").as_bytes()));
    }
    inner.extend_from_slice(b"0000");
    let mut band1 = vec![1_u8];
    band1.extend_from_slice(&inner);
    body.extend_from_slice(&pkt(&band1));
    body.extend_from_slice(b"0000");
    body
}

fn commit_cargo_change(repo_dir: &Path, message: &str) -> Result<gix::ObjectId> {
    let repo = discover(repo_dir)?;
    let workdir = absolute_workdir(&repo)?;
    let parent = repo.head_commit()?;
    write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        message,
        &[repo_dir.join("Cargo.toml")],
    )?
    .context("expected Cargo.toml commit")
}

async fn push_via_blocking(
    repo_path: &Path,
    server: &MockServer,
    new_oid: gix::ObjectId,
    token: &str,
) -> Result<()> {
    let repo_path = repo_path.to_path_buf();
    let url = format!("{}/owner/repo.git", server.uri());
    let token = token.to_owned();
    task::spawn_blocking(move || {
        let repo = discover(&repo_path)?;
        push_branch(&repo, &url, "verctl/release/main", new_oid, &token)
    })
    .await
    .context("join push task")?
}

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

    let new_oid = commit_cargo_change(built.path(), "chore(release): version packages").unwrap();
    let new_hex = new_oid.to_string();

    let token = "ghs_secret_smart_http_token_99";
    let expected_auth = "Basic eC1hY2Nlc3MtdG9rZW46Z2hzX3NlY3JldF9zbWFydF9odHRwX3Rva2VuXzk5";
    let server = MockServer::start().await;

    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .and(matchers::query_param("service", "git-receive-pack"))
        .and(matchers::header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(info_refs_body(
            &[(&base_sha, "refs/heads/main")],
            "report-status side-band-64k",
        )))
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/owner/repo.git/git-receive-pack"))
        .and(matchers::header("authorization", expected_auth))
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

    push_via_blocking(built.path(), &server, new_oid, token)
        .await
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
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"git push GET info/refs failed with HTTP 401: unauthorized for <redacted>"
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
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"git push POST git-receive-pack failed with HTTP 500: server rejected <redacted>"
    );
}
