//! `release` drafts a Release with no tag, uploads its assets, publishes to
//! the registries, then publishes the draft, which creates the tag. `status`
//! and `release` see each state through the binary.

mod harness;
mod packslip;
mod proofs;
mod release_flow;

use std::path::Path;
use std::process::Output;

use harness::{
    TAG, TARBALL, Upload, assert_only_reads, crates_io, crates_with_a_packslip, draft_full_release,
    listed, new_release, proof_crate, release_against, requests, tag_after,
};
use indoc::indoc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;
use crate::common::mocks::github_not_found as not_found;
use crate::common::{
    Root, SnapshotScope, Suite, TestRepo, cargo_manifest, off_actions, raw_output,
};

const CONFIG: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
        publisher: none
    assets:
      linux-x64:
        timeout_minutes: 30
"};

fn manifest(version: &str) -> String {
    cargo_manifest("demo", version)
}

/// A repository whose first commit sets `demo` to 1.0.0 and whose second sets
/// 1.1.0, with `origin/main` at the second. Returns the repo and both commits.
fn two_versions<'suite>(suite: &'suite Suite, name: &str) -> (TestRepo<'suite>, String, String) {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(repo.root(), CONFIG);
    repo.file("Cargo.toml", manifest("1.0.0")).file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First.
        "},
    );
    let first = repo.commit("demo 1.0.0");
    repo.file("Cargo.toml", manifest("1.1.0")).file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.1.0

            - Second.

            ## demo 1.0.0

            - First.
        "},
    );
    let second = repo.commit("demo 1.1.0");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &second]);
    (repo, first, second)
}

fn draft_release_json(tag: &str, assets: &[&str]) -> serde_json::Value {
    release_json(tag, &serde_json::json!(true), assets)
}

fn published_release_json(tag: &str, assets: &[&str]) -> serde_json::Value {
    release_json(tag, &serde_json::json!(false), assets)
}

fn release_json(tag: &str, draft: &serde_json::Value, assets: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "id": 1,
        "html_url": format!("https://github.com/acme/demo/releases/tag/{tag}"),
        "tag_name": tag,
        "draft": draft,
        "immutable": false,
        "assets": assets
            .iter()
            .map(|name| serde_json::json!({ "name": name, "state": "uploaded" }))
            .collect::<Vec<_>>()
    })
}

async fn tag_at(server: &MockServer, tag: &str, sha: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": format!("refs/tags/{tag}"),
            "node_id": "R",
            "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{tag}"),
            "object": {
                "type": "commit",
                "sha": sha,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{sha}")
            }
        })))
        .mount(server)
        .await;
}

/// GitHub as the two versions leave it: 1.1.0 published with its tarball, and
/// 1.0.0 a draft with none, which only the list shows.
async fn github_with_an_old_draft(first: &str, second: &str) -> MockServer {
    let server = MockServer::start().await;
    tag_at(&server, "v1.1.0", second).await;
    tag_at(&server, "v1.0.0", first).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v1.1.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_release_json(
                "v1.1.0",
                &["demo_1.1.0_linux_x64.tar.gz"],
            )),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v1.0.0"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            published_release_json("v1.1.0", &["demo_1.1.0_linux_x64.tar.gz"]),
            draft_release_json("v1.0.0", &[])
        ])))
        .mount(&server)
        .await;
    server
}

fn run(root: &Path, server: &MockServer, args: &[&str]) -> Output {
    off_actions()
        .current_dir(root)
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", server.uri())
        .args(args)
        .output()
        .unwrap()
}

/// GitHub as HEAD's version leaves it: 1.1.0 a draft with no tarball, which
/// only the list shows. The tag exists.
async fn github_with_a_draft_at_head(second: &str) -> MockServer {
    let server = MockServer::start().await;
    tag_at(&server, "v1.1.0", second).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v1.1.0"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!([draft_release_json("v1.1.0", &[])])),
        )
        .mount(&server)
        .await;
    server
}

fn plan(root: &Root<'_>, server: &MockServer) -> String {
    let out = root.path().join("github-output");
    let output = run(
        root.path(),
        server,
        &["status", "--github-output", out.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    root.read("github-output")
}

/// A draft at a version HEAD does not contain stays unreleased.
/// HEAD's own Release is complete, so the plan is empty and names nothing of
/// the older commit.
#[tokio::test]
async fn a_draft_at_a_version_head_no_longer_holds_is_not_planned() {
    let suite = Suite::new("drafts-old-not-planned");
    let (repo, first, second) = two_versions(&suite, "old");
    let server = github_with_an_old_draft(&first, &second).await;
    let written = plan(repo.root(), &server);
    let _guard = SnapshotScope::new()
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description(
            "`status --github-output` when an older draft remains open after HEAD released",
        )
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("drafts_older_version_not_planned", written);
}

/// A draft at HEAD's version is planned at HEAD: the plan lists HEAD, the
/// asset job the draft lacks, and the assets it expects as comma-separated
/// file names.
#[tokio::test]
async fn a_draft_at_head_is_planned_at_head_with_its_assets() {
    let suite = Suite::new("drafts-head-planned");
    let (repo, _, second) = two_versions(&suite, "head");
    let server = github_with_a_draft_at_head(&second).await;
    let written = plan(repo.root(), &server);
    let _guard = SnapshotScope::new()
        .literal(&second, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` when a draft at HEAD lacks declared assets")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("drafts_draft_at_head_planned", written);
}

/// `release` at a commit whose Release is finished does nothing, even though
/// an older version's draft is still open. A finalize leg runs there after
/// another leg finished its Release.
#[tokio::test]
async fn release_at_a_finished_commit_reports_nothing_to_release() {
    let suite = Suite::new("drafts-finished-commit");
    let (repo, first, second) = two_versions(&suite, "finished");
    let server = github_with_an_old_draft(&first, &second).await;
    let output = run(repo.path(), &server, &["release", "--color", "never"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nothing to release"), "{stdout}");
}

/// `--releases-only` starts no publisher, so a package the registry does not
/// list stops the run before any upload.
#[tokio::test]
async fn releases_only_refuses_a_package_the_registry_lacks() {
    let suite = Suite::new("drafts-releases-only-refuses");
    let root = suite.scenario("refuses");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
                query: ["true"]
        "#},
    );
    root.file("Cargo.toml", manifest("0.0.1"));
    root.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.0.1

            - First.
        "},
    );
    common::on_default_branch(&root);
    let server = MockServer::start().await;
    for missing in [
        "/repos/acme/demo/git/ref/tags/v0.0.1",
        "/repos/acme/demo/releases/tags/v0.0.1",
    ] {
        Mock::given(method("GET"))
            .and(path(missing))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "message": "Not Found",
                "documentation_url": "https://docs.github.com"
            })))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let output = run(
        root.path(),
        &server,
        &["release", "--releases-only", "--color", "never"],
    );
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let said = format!("{stderr}{stdout}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        said.contains("--releases-only starts no publisher"),
        "{said}"
    );
}

/// `release --dry-run` with a missing owner lists the package still to
/// release, fails the same `registry` check naming the crate, and writes
/// nothing.
#[tokio::test]
async fn a_dry_run_runs_the_proof() {
    let suite = Suite::new("drafts-dry-run-proof");
    let root = suite.scenario("repo");
    let head = proof_crate(&root, "owners: [any-victor]\n");
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(
        root.path(),
        &github,
        &registry,
        &["--dry-run", "--format", "pretty"],
    );
    assert!(!output.status.success(), "{output:?}");
    SnapshotScope::new()
        .description("`release --dry-run --format pretty` when a crate lacks a declared owner")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!("drafts_dry_run_missing_owner", raw_output(&output));
        });
    assert_only_reads(&requests(&github).await);
    assert_only_reads(&requests(&registry.0).await);
    assert_only_reads(&requests(&registry.1).await);
}

/// A draft that contains every tarball but not the bundle is still pending,
/// and the plan names the manifest and the attestation mode the signing step
/// reads.
#[tokio::test]
async fn a_draft_without_its_bundle_is_planned_with_signing_fields() {
    let suite = Suite::new("drafts-without-bundle-planned");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates_with_a_packslip(&root, &server.uri(), &[("core", Upload::Listed)]);
    let uri = server.uri();
    tag_after(&server, TAG, &head, 3).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(not_found())
        .mount(&server)
        .await;
    listed(
        &server,
        serde_json::json!([draft_full_release(&uri, 1, TAG, &head, &[TARBALL])]),
    )
    .await;
    let written = plan(&root, &server);
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` with a draft and no packslip signing fields")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("drafts_without_bundle_signing_fields", written);
}
