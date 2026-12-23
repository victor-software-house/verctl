use std::path::Path;
use std::process::Output;

use indoc::indoc;
use serde_json::json;
use tokio::task;
use wiremock::matchers::{
    body_partial_json, body_string_contains, method, path, path_regex, query_param,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;
use crate::common::{Suite, TestRepo};

const COMMIT_OID: &str = "1111111111111111111111111111111111111111";
const PR_URL: &str = "https://github.com/acme/demo/pull/42";

fn rc_repo<'a>(suite: &'a Suite, name: &str) -> TestRepo<'a> {
    let root = suite.scenario(name);
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                prerelease: rc
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#},
    );
    root.file(
        ".changeset/bump.md",
        indoc! {"
            ---
            demo: patch
            ---

            Add feature.
        "},
    );
    let repo = TestRepo::init(root);
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    repo
}

fn mixed_repo<'a>(suite: &'a Suite, name: &str) -> TestRepo<'a> {
    let root = suite.scenario(name);
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: core
                path: crates/core/Cargo.toml
                prerelease: rc
              - name: cli
                path: crates/cli/Cargo.toml
        "},
    );
    root.file(
        "crates/core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "core"
            version = "0.1.0"
        "#},
    );
    root.file(
        "crates/cli/Cargo.toml",
        indoc! {r#"
            [package]
            name = "cli"
            version = "0.1.0"
        "#},
    );
    root.file(
        ".changeset/bump.md",
        indoc! {"
            ---
            core: patch
            cli: patch
            ---

            Mixed bump.
        "},
    );
    let repo = TestRepo::init(root);
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    repo
}

fn stable_update_repo<'a>(suite: &'a Suite, name: &str) -> TestRepo<'a> {
    let root = suite.scenario(name);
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
            version = "0.2.0-rc.1"
        "#},
    );
    root.file(
        ".changeset/ready.md",
        indoc! {"
            ---
            demo: promote
            ---

            Ready for stable.
        "},
    );
    let repo = TestRepo::init(root);
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    repo
}

async fn mount_commit_mocks(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/git/refs"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "ok": true })))
        .mount(server)
        .await;
    Mock::given(method("DELETE"))
        .and(path_regex(
            r"^/repos/acme/demo/git/refs/heads/verctl-staging/",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("createCommitOnBranch"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "createCommitOnBranch": {
                    "commit": { "oid": COMMIT_OID }
                }
            }
        })))
        .expect(1)
        .mount(server)
        .await;
}

async fn mount_rules(server: &MockServer, rules: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/rules/branches/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(rules))
        .expect(1)
        .mount(server)
        .await;
}

async fn mount_new_pr_and_node(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": PR_URL,
            "locked": false,
            "head": { "ref": "verctl/release/main", "sha": COMMIT_OID },
            "base": { "ref": "main", "sha": COMMIT_OID }
        })))
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "title": "chore(release): version packages",
            "body": "Release body",
            "auto_merge": null
        })))
        .expect(1)
        .mount(server)
        .await;
}

async fn run_bump(
    dir: &Path,
    server_uri: &str,
    args: Vec<&'static str>,
    extra_env: Vec<(&'static str, &'static str)>,
) -> Output {
    let dir = dir.to_path_buf();
    let uri = server_uri.to_owned();
    task::spawn_blocking(move || {
        let mut cmd = common::verctl();
        cmd.current_dir(&dir)
            .env("GITHUB_REPOSITORY", "acme/demo")
            .env("GITHUB_TOKEN", "app-token")
            .env("GITHUB_API_URL", &uri)
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_REF_NAME")
            .env_remove("VERCTL_JOB_TOKEN")
            .env("VERCTL_DEFAULT_BRANCH", "main")
            .args(args);
        for (key, value) in extra_env {
            cmd.env(key, value);
        }
        cmd.output().expect("spawn")
    })
    .await
    .expect("join")
}

#[test]
fn auto_merge_prerelease_requires_pr_before_writing() {
    let suite = Suite::new("release-auto-merge-requires-pr");
    let repo = rc_repo(&suite, "no-pr");
    let output = common::verctl()
        .current_dir(repo.path())
        .args(["bump", "--auto-merge-prerelease"])
        .output()
        .expect("spawn");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("--auto-merge-prerelease requires --pr"),
        "{stderr}"
    );
    assert!(repo.root().exists(".changeset/bump.md"));
}

#[tokio::test]
async fn auto_merge_prerelease_refuses_job_token_before_writing() {
    let suite = Suite::new("release-auto-merge-job-token");
    let repo = rc_repo(&suite, "job-token");
    let server = MockServer::start().await;
    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec![
            "bump",
            "--pr",
            "--auto-merge-prerelease",
            "--format",
            "json",
        ],
        vec![("VERCTL_JOB_TOKEN", "app-token")],
    )
    .await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("GitHub App token"), "{stderr}");
    assert!(repo.root().exists(".changeset/bump.md"));
}

#[tokio::test]
async fn auto_merge_prerelease_skips_with_notice_without_required_checks() {
    let suite = Suite::new("release-auto-merge-no-checks");
    let repo = rc_repo(&suite, "no-checks");
    let server = MockServer::start().await;
    mount_rules(&server, json!([{ "type": "pull_request" }])).await;
    mount_commit_mocks(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": PR_URL,
            "locked": false,
            "head": { "ref": "verctl/release/main", "sha": COMMIT_OID },
            "base": { "ref": "main", "sha": COMMIT_OID }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("enablePullRequestAutoMerge"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec![
            "bump",
            "--pr",
            "--auto-merge-prerelease",
            "--format",
            "json",
        ],
        vec![],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(value["pr"], PR_URL);
    assert!(value.get("auto_merge").is_none(), "{value}");
    let notice = value["notices"][0].as_str().unwrap_or("");
    assert!(notice.contains("required_status_checks"), "{value}");
}

#[tokio::test]
async fn bump_without_auto_merge_flag_leaves_existing_rc_auto_merge_untouched() {
    let suite = Suite::new("release-auto-merge-leave");
    let repo = rc_repo(&suite, "leave");
    let server = MockServer::start().await;
    mount_commit_mocks(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "number": 42,
            "html_url": PR_URL,
            "base": { "sha": COMMIT_OID },
            "body": "old rc notes",
            "auto_merge": { "merge_method": "merge" }
        }])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": PR_URL,
            "locked": false,
            "head": { "ref": "verctl/release/main", "sha": COMMIT_OID },
            "base": { "ref": "main", "sha": COMMIT_OID }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("disablePullRequestAutoMerge"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec!["bump", "--pr", "--format", "json"],
        vec![],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(value["pr"], PR_URL);
    assert!(value.get("auto_merge").is_none(), "{value}");
}

#[tokio::test]
async fn bump_without_auto_merge_flag_disarms_stable_update() {
    let suite = Suite::new("release-auto-merge-disarm-default");
    let repo = stable_update_repo(&suite, "disarm-default");
    let server = MockServer::start().await;
    mount_commit_mocks(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "number": 42,
            "html_url": PR_URL,
            "base": { "sha": COMMIT_OID },
            "body": "old rc notes",
            "auto_merge": { "merge_method": "merge" }
        }])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": PR_URL,
            "locked": false,
            "head": { "ref": "verctl/release/main", "sha": COMMIT_OID },
            "base": { "ref": "main", "sha": COMMIT_OID }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "auto_merge": { "merge_method": "merge" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("disablePullRequestAutoMerge"))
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
    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec!["bump", "--pr", "--format", "json"],
        vec![],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(value["pr"], PR_URL);
    assert_eq!(value["auto_merge"], "disabled");
}

#[tokio::test]
async fn auto_merge_prerelease_enables_merge_queue_for_rc_only_plan() {
    let suite = Suite::new("release-auto-merge-queue");
    let repo = rc_repo(&suite, "queue");
    let server = MockServer::start().await;
    mount_rules(
        &server,
        json!([
            { "type": "required_status_checks" },
            { "type": "merge_queue" }
        ]),
    )
    .await;
    mount_commit_mocks(&server).await;
    mount_new_pr_and_node(&server).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("enablePullRequestAutoMerge"))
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

    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec![
            "bump",
            "--pr",
            "--auto-merge-prerelease",
            "--format",
            "json",
        ],
        vec![],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(value["pr"], PR_URL);
    assert_eq!(value["auto_merge"], "enabled");
}

#[tokio::test]
async fn auto_merge_prerelease_enables_squash_without_merge_queue() {
    let suite = Suite::new("release-auto-merge-squash");
    let repo = rc_repo(&suite, "squash");
    let server = MockServer::start().await;
    mount_rules(&server, json!([{ "type": "required_status_checks" }])).await;
    mount_commit_mocks(&server).await;
    mount_new_pr_and_node(&server).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_partial_json(json!({
            "variables": {
                "input": {
                    "pullRequestId": "PR_node_42",
                    "commitHeadline": "chore(release): version packages (#42)"
                }
            }
        })))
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

    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec![
            "bump",
            "--pr",
            "--auto-merge-prerelease",
            "--format",
            "json",
        ],
        vec![],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(value["pr"], PR_URL);
    assert_eq!(value["auto_merge"], "enabled");
}

#[tokio::test]
async fn auto_merge_prerelease_disarms_armed_pr_when_updated_to_stable() {
    let suite = Suite::new("release-auto-merge-disarm");
    let repo = stable_update_repo(&suite, "disarm");
    let server = MockServer::start().await;
    mount_commit_mocks(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "number": 42,
            "html_url": PR_URL,
            "base": { "sha": COMMIT_OID },
            "body": "old rc notes",
            "auto_merge": { "merge_method": "merge" }
        }])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": PR_URL,
            "locked": false,
            "head": { "ref": "verctl/release/main", "sha": COMMIT_OID },
            "base": { "ref": "main", "sha": COMMIT_OID }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node_id": "PR_node_42",
            "auto_merge": { "merge_method": "merge" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("disablePullRequestAutoMerge"))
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

    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec![
            "bump",
            "--pr",
            "--auto-merge-prerelease",
            "--format",
            "json",
        ],
        vec![],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(value["pr"], PR_URL);
    assert_eq!(value["auto_merge"], "disabled");
}

#[tokio::test]
async fn auto_merge_prerelease_skips_mixed_rc_and_stable_plan() {
    let suite = Suite::new("release-auto-merge-mixed");
    let repo = mixed_repo(&suite, "mixed");
    let server = MockServer::start().await;
    mount_commit_mocks(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": PR_URL,
            "locked": false,
            "head": { "ref": "verctl/release/main", "sha": COMMIT_OID },
            "base": { "ref": "main", "sha": COMMIT_OID }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("enablePullRequestAutoMerge"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let output = run_bump(
        repo.path(),
        &server.uri(),
        vec![
            "bump",
            "--pr",
            "--auto-merge-prerelease",
            "--format",
            "json",
        ],
        vec![],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(value["pr"], PR_URL);
    assert!(value.get("auto_merge").is_none(), "{value}");
}
