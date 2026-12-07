use std::path::Path;

use indoc::indoc;
use verctl::pending::Assets;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::harness::{
    TAG, Upload, assert_only_reads, crates, crates_io, listed, new_release, proof_crate,
    published_full_release, release, release_against, requests, sent,
};
use super::run;
use crate::common::mocks::{github_not_found as not_found, tag_ref};
use crate::common::{SnapshotScope, Suite, TestRepo, off_actions, printed, raw_output};

/// `demo` lost owner `any-victor` after the merge: the `registry` check of
/// the release proof fails, and the run stops naming the crate and the login
/// before the draft. GitHub takes no write and no upload runs.
#[tokio::test]
async fn a_missing_owner_stops_the_release_before_the_draft() {
    let suite = Suite::new("drafts-missing-owner");
    let root = suite.scenario("repo");
    let head = proof_crate(&root, "owners: [any-victor]\n");
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(root.path(), &github, &registry, &[]);
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(raw_output(&output), @"
    ver: the release proof failed, and nothing was published:
    demo: lacks owner any-victor on crates.io, which lists alice; add it with `cargo owner --add`, or change owners in .config/ver.toml
    ");
    let seen = requests(&github).await;
    assert!(
        seen.iter()
            .all(|(by, _)| !matches!(by.as_str(), "POST" | "PATCH" | "DELETE")),
        "{seen:?}"
    );
    assert!(!sent(&seen, "GET", "/__upload/"), "{seen:?}");
}

/// With the default `release_checks` and no `VERCTL_OWNER_TOKEN`, the run
/// proves `registry`, reports `trust` as skipped naming the variable, and
/// goes on to release. No request reads the trusted publishers.
#[tokio::test]
async fn trust_is_skipped_without_the_owner_token() {
    let suite = Suite::new("drafts-trust-skipped");
    let root = suite.scenario("repo");
    let head = proof_crate(&root, "owners: [any-victor]\n");
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["any-victor"]).await;
    let output = release_against(root.path(), &github, &registry, &[]);
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains("skipped trust, VERCTL_OWNER_TOKEN is unset"),
        "{said}"
    );
    let asked = requests(&registry.1).await;
    assert!(sent(&asked, "GET", "/crates/demo/owners"), "{asked:?}");
    assert!(
        !sent(&asked, "GET", "/trusted_publishing/github_configs"),
        "{asked:?}"
    );
    let seen = requests(&github).await;
    assert!(
        sent(&seen, "PATCH", "/repos/acme/demo/releases/1"),
        "{seen:?}"
    );
}

/// `release_checks: []` turns the proof off: the run releases, and the
/// crates.io API receives no request.
#[tokio::test]
async fn an_empty_release_checks_runs_no_proof() {
    let suite = Suite::new("drafts-empty-release-checks");
    let root = suite.scenario("repo");
    let head = proof_crate(
        &root,
        indoc! {"
            owners: [any-victor]
            release_checks: []
        "},
    );
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(root.path(), &github, &registry, &[]);
    assert!(output.status.success(), "{output:?}");
    let asked = requests(&registry.1).await;
    assert!(asked.is_empty(), "{asked:?}");
    let seen = requests(&github).await;
    assert!(sent(&seen, "POST", "/repos/acme/demo/releases"), "{seen:?}");
}

/// A failed release proof stops the dry run as it stops the release: the
/// report shows the proof's rows and no later read refuses first, so a tag at
/// another commit is not reached.
#[tokio::test]
async fn a_failed_proof_stops_a_dry_run_before_the_tag_read() {
    let suite = Suite::new("drafts-failed-proof-stops-dry-run");
    let repo = TestRepo::init(suite.scenario("repo"));
    let older = proof_crate(repo.root(), "owners: [any-victor]\n");
    repo.file("README", "later\n");
    let head = repo.commit("docs: later");
    repo.git(&["update-ref", "refs/remotes/origin/main", &head]);
    let github = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.4.0"))
        .respond_with(tag_ref("v0.4.0", &older))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.4.0"))
        .respond_with(not_found())
        .mount(&github)
        .await;
    listed(&github, serde_json::json!([])).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(repo.path(), &github, &registry, &["--dry-run"]);
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(raw_output(&output), @"
    name	version	via
    demo	0.4.0	cargo

    dry-run	nothing published
    skipped	trust, VERCTL_OWNER_TOKEN is unset

    error	registry: demo: lacks owner any-victor on crates.io, which lists alice; add it with `cargo owner --add`, or change owners in .config/ver.toml
    ");
    assert_only_reads(&requests(&github).await);
}

/// A tag at another commit fails the dry run as it fails the run, with the
/// same message, before any upload or write.
#[tokio::test]
async fn a_dry_run_fails_on_a_tag_at_another_commit() {
    let suite = Suite::new("drafts-dry-run-tag-other-commit");
    let repo = TestRepo::init(suite.scenario("repo"));
    let server = MockServer::start().await;
    let older = crates(
        repo.root(),
        &server.uri(),
        &[("core", Upload::Succeeds), ("app", Upload::Succeeds)],
        Assets::Skip,
    );
    repo.file("README", "later\n");
    let head = repo.commit("docs: later");
    repo.git(&["update-ref", "refs/remotes/origin/main", &head]);
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{TAG}")))
        .respond_with(tag_ref(TAG, &older))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_full_release(
                &server.uri(),
                1,
                TAG,
                &older,
                &[],
            )),
        )
        .mount(&server)
        .await;
    let output = release(repo.path(), &server, &["--dry-run"]);
    assert!(!output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains(&format!("tag {TAG} names {older}, not HEAD {head}")),
        "{said}"
    );
    assert_only_reads(&requests(&server).await);
}

/// A workflow change at the default branch fails the dry run with the
/// workflow message, before any token or read, and `--allow-workflow-change`
/// lets it plan the release and list the proof it went past.
#[tokio::test]
async fn a_dry_run_fails_on_a_workflow_change_unless_allowed() {
    let suite = Suite::new("drafts-dry-run-workflow-change");
    let repo = TestRepo::init(suite.scenario("repo"));
    let server = MockServer::start().await;
    crates(
        repo.root(),
        &server.uri(),
        &[("core", Upload::Succeeds)],
        Assets::Skip,
    );
    repo.file(".github/workflows/ci.yml", "on: push\n");
    let at_release = repo.commit("ci: push");
    repo.file(".github/workflows/ci.yml", "on: [push, pull_request]\n");
    let tip = repo.commit("ci: run on pull requests");
    repo.git(&["update-ref", "refs/remotes/origin/main", &tip]);
    repo.git(&["checkout", "-q", "--detach", &at_release]);
    new_release(&server, &at_release, &[]).await;
    let refused = release(repo.path(), &server, &["--dry-run"]);
    assert!(!refused.status.success(), "{refused:?}");
    let scope = SnapshotScope::new()
        .literal(&at_release, "<at-release>")
        .literal(&tip, "<tip>")
        .literal(&at_release[..7], "<at-release-short>")
        .literal(&tip[..7], "<tip-short>");
    scope.bind(|| {
        insta::assert_snapshot!(String::from_utf8_lossy(&refused.stderr), @"
        ver: release refuses this commit: .github/workflows/ at HEAD
        <at-release> differs from the default branch at
        <tip>; pass --allow-workflow-change to
        release anyway
        ");
    });
    assert_eq!(requests(&server).await, Vec::<(String, String)>::new());
    let allowed = release(
        repo.path(),
        &server,
        &["--dry-run", "--allow-workflow-change"],
    );
    assert!(allowed.status.success(), "{allowed:?}");
    scope.bind(|| {
        insta::assert_snapshot!(raw_output(&allowed), @"
        name	version	via
        core	0.4.0	cargo

        release	would create v0.4.0
        dry-run	nothing published
        allowed	workflow-change: .github/workflows/ at HEAD <at-release> differs from the default branch at <tip>
        skipped	trust, VERCTL_OWNER_TOKEN is unset
        ");
    });
    assert_only_reads(&requests(&server).await);
}

/// The dry run's report as JSON, in `root` against `server`.
fn dry_run_json(root: &Path, server: &MockServer) -> serde_json::Value {
    let output = run(
        root,
        server,
        &[
            "--format",
            "json",
            "--color",
            "never",
            "release",
            "--dry-run",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// A version the registry lists is reported as present and plans no upload,
/// and the crate it still lacks is planned.
#[tokio::test]
async fn a_dry_run_reports_a_listed_version_as_present() {
    let suite = Suite::new("drafts-dry-run-listed-present");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed), ("app", Upload::Succeeds)],
        Assets::Skip,
    );
    new_release(&server, &head, &[]).await;
    let report = dry_run_json(root.path(), &server);
    assert_eq!(report["outcome"], "released");
    let packages = report["packages"].as_array().unwrap();
    let rows: Vec<(&str, &serde_json::Value)> = packages
        .iter()
        .map(|row| (row["name"].as_str().unwrap(), &row["note"]))
        .collect();
    assert_eq!(
        rows,
        [
            ("core", &serde_json::json!("already")),
            ("app", &serde_json::Value::Null)
        ]
    );
    assert_eq!(
        report["releases"],
        serde_json::json!(["would create v0.4.0"])
    );
    assert_only_reads(&requests(&server).await);
}

/// A Release published at HEAD that lacks a declared tarball is reported as
/// completed, not created, and the run needs no `--assets-dir` to say so.
#[tokio::test]
async fn a_dry_run_reports_a_published_release_as_completed() {
    let suite = Suite::new("drafts-dry-run-published-completed");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed)],
        Assets::Include,
    );
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{TAG}")))
        .respond_with(tag_ref(TAG, &head))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_full_release(
                &server.uri(),
                1,
                TAG,
                &head,
                &[],
            )),
        )
        .mount(&server)
        .await;
    let report = dry_run_json(root.path(), &server);
    assert_eq!(
        report["releases"],
        serde_json::json!(["would complete v0.4.0"])
    );
    assert_only_reads(&requests(&server).await);
}

/// The dry run reads GitHub as the run does, so it fails without a token and
/// names the variable, before any request.
#[tokio::test]
async fn a_dry_run_without_a_token_fails_naming_it() {
    let suite = Suite::new("drafts-dry-run-no-token");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    crates(
        &root,
        &server.uri(),
        &[("core", Upload::Succeeds)],
        Assets::Skip,
    );
    let output = off_actions()
        .current_dir(root.path())
        .env("GITHUB_API_URL", server.uri())
        .args(["release", "--color", "never", "--dry-run"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("GITHUB_TOKEN"), "{stderr}");
    assert_eq!(requests(&server).await, Vec::<(String, String)>::new());
}
