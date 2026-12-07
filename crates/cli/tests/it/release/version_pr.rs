use std::path::Path;

use indoc::indoc;
use serde_json::json;
use tokio::task;
use verctl::{fragment, release};
use wiremock::matchers::{body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;
use crate::common::{Suite, TestRepo};

/// With no `GITHUB_REF_NAME`, no `VERCTL_DEFAULT_BRANCH`, and no
/// `origin/HEAD`, `version --pr` fails before it writes anything instead of
/// opening the Version PR against `main`.
#[test]
fn prepare_pr_without_a_known_base_fails_before_writing() {
    let suite = Suite::new("release-pr-unknown-base");
    let repo = TestRepo::init(common::demo_root(&suite));
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    let output = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_TOKEN", "unused")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_REF_NAME")
        .env_remove("VERCTL_DEFAULT_BRANCH")
        .args(["bump", "--pr"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: cannot tell which branch the Version PR targets: set VERCTL_DEFAULT_BRANCH,
    or run `git remote set-head origin --auto`
    ");
    assert!(
        repo.root().exists(".changeset/bump.md"),
        "the fragment stays"
    );
    assert_eq!(
        repo.root().read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#}
    );
}

fn open_version_pr_json(pr_url: &str, base_sha: &str) -> serde_json::Value {
    json!([{
        "id": 1,
        "number": 42,
        "url": "https://api.github.com/repos/acme/demo/pulls/42",
        "html_url": pr_url,
        "locked": false,
        "head": {
            "ref": "verctl/release/main",
            "sha": "0000000000000000000000000000000000000001",
            "repo": {
                "id": 2,
                "name": "demo",
                "full_name": "acme/demo",
                "url": "https://api.github.com/repos/acme/demo"
            }
        },
        "base": {
            "ref": "main",
            "sha": base_sha
        }
    }])
}

async fn run_version_pr_json(root: &Path, server: &MockServer) -> serde_json::Value {
    let uri = server.uri();
    let dir = root.to_path_buf();
    let output = task::spawn_blocking(move || {
        common::verctl()
            .current_dir(&dir)
            .env("GITHUB_REPOSITORY", "acme/demo")
            .env("GITHUB_TOKEN", "test-token")
            .env("GITHUB_API_URL", &uri)
            .env_remove("GITHUB_REF_NAME")
            .env("VERCTL_DEFAULT_BRANCH", "main")
            .args(["bump", "--pr", "--format", "json"])
            .output()
            .expect("spawn")
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("JSON")
}

#[tokio::test]
async fn version_pr_closes_stale_open_pr_with_release_commit_comment() {
    let suite = Suite::new("release-close-stale-pr");
    let root = suite.scenario("stale");
    common::write_demo_package(&root);
    common::on_default_branch(&root);
    let head = common::git(root.path(), &["rev-parse", "HEAD"]);
    let pr_url = "https://github.com/acme/demo/pull/42";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(open_version_pr_json(pr_url, &head)))
        .expect(1)
        .mount(&server)
        .await;
    let expected_comment =
        format!("Closing this Version PR: no pending fragments remain on `main` at {head}.");
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/issues/42/comments"))
        .and(body_partial_json(json!({ "body": expected_comment })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 99 })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/pulls/42"))
        .and(body_partial_json(json!({ "state": "closed" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 42,
            "state": "closed",
            "html_url": pr_url
        })))
        .expect(1)
        .mount(&server)
        .await;

    let value = run_version_pr_json(root.path(), &server).await;
    assert_eq!(value["closed_pr"], pr_url);
    assert!(value["pr"].is_null(), "{value}");
}

#[tokio::test]
async fn version_pr_noops_when_no_stale_pr_is_open() {
    let suite = Suite::new("release-no-stale-pr");
    let root = suite.scenario("noop");
    common::write_demo_package(&root);
    common::on_default_branch(&root);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;

    let value = run_version_pr_json(root.path(), &server).await;
    assert_eq!(value["pr"], "no-op");
    assert!(value.get("closed_pr").is_none(), "{value}");
}

#[tokio::test]
async fn version_pr_does_not_close_pr_based_on_newer_commit() {
    let suite = Suite::new("release-keep-newer-pr");
    let root = suite.scenario("newer");
    common::write_demo_package(&root);
    common::on_default_branch(&root);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(open_version_pr_json(
                "https://github.com/acme/demo/pull/42",
                "ffffffffffffffffffffffffffffffffffffffff",
            )),
        )
        .expect(1)
        .mount(&server)
        .await;

    let value = run_version_pr_json(root.path(), &server).await;
    assert_eq!(value["pr"], "no-op");
    assert!(value.get("closed_pr").is_none(), "{value}");
}

#[tokio::test]
async fn version_pr_preserves_open_promotion_pr_while_package_is_prerelease() {
    let suite = Suite::new("release-keep-promotion-pr");
    let root = suite.scenario("grad");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.8.0-rc.2"
        "#},
    );
    common::on_default_branch(&root);
    let head = common::git(root.path(), &["rev-parse", "HEAD"]);
    let mut pr = open_version_pr_json("https://github.com/acme/demo/pull/42", &head);
    pr[0]["body"] = json!(
        release::pr_body_with_promoted(
            indoc! {"
                ## demo 0.8.0

                - Ready.
            "},
            &["demo".to_owned()],
        )
        .unwrap()
    );
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr))
        .expect(1)
        .mount(&server)
        .await;

    let value = run_version_pr_json(root.path(), &server).await;
    assert_eq!(value["pr"], "no-op");
    assert!(value.get("closed_pr").is_none(), "{value}");
}

#[test]
fn version_pr_noops_with_token_when_no_github_remote() {
    let suite = Suite::new("release-no-remote-pr");
    let root = suite.scenario("local");
    common::write_demo_package(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .env("GITHUB_TOKEN", "test-token")
        .env_remove("GITHUB_REPOSITORY")
        .env_remove("GITHUB_REF_NAME")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .args(["bump", "--pr", "--format", "json"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(value["pr"], "no-op");
    assert!(value.get("closed_pr").is_none(), "{value}");
}
