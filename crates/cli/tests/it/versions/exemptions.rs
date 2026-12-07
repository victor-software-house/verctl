use std::process::Command;

use indoc::indoc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{check_cmd, checks_cmd, repo_with_origin_main, version_pr, write_crate};
use crate::common::{Root, Suite};

#[test]
fn pull_request_head_ref_is_not_an_exemption() {
    let suite = Suite::new("versions-pr-head-ref");
    let repo = repo_with_origin_main(&suite, "head", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_HEAD_REF", "verctl/release/main")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A GitHub API that answers pull request 7 with its head repository, head
/// branch, and base.
async fn pull_api(head_repo: &str, head_ref: &str, base_ref: &str) -> MockServer {
    let server = MockServer::start().await;
    let body = serde_json::json!({
        "id": 1,
        "number": 7,
        "url": "https://api.github.com/repos/owner/demo/pulls/7",
        "locked": false,
        "labels": [{"id": 1, "node_id": "L", "url": "https://api.github.com/l", "name": "verctl:version", "color": "ffffff", "default": false}],
        "head": {
            "ref": head_ref,
            "sha": "0000000000000000000000000000000000000001",
            "repo": {"id": 2, "name": "demo", "full_name": head_repo, "url": format!("https://api.github.com/repos/{head_repo}")}
        },
        "base": {"ref": base_ref, "sha": "0000000000000000000000000000000000000002"}
    });
    Mock::given(method("GET"))
        .and(path("/repos/owner/demo/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    server
}

/// `check versions` as the CI job of pull request 7 runs it, with the pull
/// request read from `server`. The payload claims a Version PR, which the
/// check must not trust.
fn pull_request_cmd(root: &Root<'_>, server: &MockServer) -> Command {
    pull_request_checks_cmd(root, server, &["versions"])
}

/// `check` with `checks` named, as the CI job of pull request 7 runs it.
fn pull_request_checks_cmd(root: &Root<'_>, server: &MockServer, checks: &[&str]) -> Command {
    let event = root.file(
        "event.json",
        r#"{"pull_request":{"number":7,"labels":[{"name":"verctl:version"}],"head":{"ref":"verctl/release/main"},"base":{"ref":"main"}}}"#,
    );
    let mut cmd = checks_cmd(root.path(), checks);
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", server.uri())
        .env("GITHUB_TOKEN", "token");
    cmd
}

/// Whether `check versions` passes for pull request 7 as `server` describes
/// it, with the changes of a Version PR.
fn pull_request_passes(server: &MockServer) -> bool {
    let suite = Suite::new("versions-pr-passes");
    let repo = version_pr(&suite, "pr");
    let output = pull_request_cmd(repo.root(), server).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.success(),
        stdout.contains("version-pr"),
        "{stdout}{stderr}"
    );
    output.status.success()
}

/// Bare `check` runs `fragments` and `served`, which need only the checkout.
/// The CI job of a Version PR, whose `check versions` reads the pull request
/// from the API, passes it with no request sent.
#[tokio::test]
async fn bare_check_sends_no_request() {
    let suite = Suite::new("versions-bare-check");
    let server = MockServer::start().await;
    let repo = version_pr(&suite, "bare");
    let output = pull_request_checks_cmd(repo.root(), &server, &[])
        .args(["--format", "pretty"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        stdout,
        indoc! {"
            fragments  ok, 0 fragment(s)
               served  ok
        "}
    );
    let requests = server.received_requests().await.expect("recorded");
    assert!(requests.is_empty(), "{requests:?}");
}

/// Named checks run in their own order, each once, and the report lists each
/// one that ran.
#[test]
fn the_report_lists_each_check_that_ran() {
    let suite = Suite::new("versions-report-checks");
    let repo = repo_with_origin_main(&suite, "report", "1.0.0");
    let output = checks_cmd(repo.path(), &["versions", "fragments", "versions"])
        .args(["--format", "pretty"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        stdout,
        indoc! {"
            fragments  ok, 0 fragment(s)
             versions  match
        "}
    );
}

/// An ordinary pull request that changes no version reads no API, so it
/// passes without a token.
#[test]
fn a_pull_request_that_changes_no_version_reads_no_api() {
    let suite = Suite::new("versions-pr-no-change");
    let repo = repo_with_origin_main(&suite, "pr", "1.0.0");
    let event = repo
        .root()
        .file("event.json", r#"{"pull_request":{"number":7}}"#);
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!stdout.contains("version-pr"), "{stdout}");
}

/// A merge queue run skips a changed version without reading the API. The
/// Version PR's own entry carries its versions, and so does every entry behind
/// it.
#[test]
fn a_merge_queue_run_skips_a_changed_version() {
    let suite = Suite::new("versions-merge-queue");
    let repo = repo_with_origin_main(&suite, "mq", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let event = repo.root().file(
        "event.json",
        r#"{"action":"checks_requested","merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-7-0000000000000000000000000000000000000001","base_ref":"refs/heads/main"}}"#,
    );
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("merge-queue"), "{stdout}");
}

#[tokio::test]
async fn the_version_pr_identity_is_exempt() {
    let server = pull_api("owner/demo", "verctl/release/main", "main").await;
    assert!(pull_request_passes(&server));
}

#[tokio::test]
async fn a_version_branch_from_a_fork_is_not_an_exemption() {
    let server = pull_api("fork/demo", "verctl/release/main", "main").await;
    assert!(!pull_request_passes(&server));
}

/// A base changed after opening does not match the head branch, whatever the
/// event payload contained.
#[tokio::test]
async fn a_retargeted_version_pr_is_not_an_exemption() {
    let server = pull_api("owner/demo", "verctl/release/main", "next").await;
    assert!(!pull_request_passes(&server));
}

/// Labels are never read: the Version PR label on an ordinary branch exempts
/// nothing.
#[tokio::test]
async fn a_labeled_ordinary_pull_request_is_not_an_exemption() {
    let server = pull_api("owner/demo", "feat/bump", "main").await;
    assert!(!pull_request_passes(&server));
}

#[test]
fn issue_event_label_is_not_an_exemption() {
    let suite = Suite::new("versions-issue-label");
    let repo = repo_with_origin_main(&suite, "issue", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let event = repo.root().file(
        "event.json",
        r#"{"issue":{"labels":[{"name":"verctl:version"}]}}"#,
    );
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn github_ref_name_is_not_an_exemption() {
    let suite = Suite::new("versions-ref-name");
    let repo = repo_with_origin_main(&suite, "ref", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_REF_NAME", "verctl/release/main")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
