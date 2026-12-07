mod commands;
mod configs;
mod output;
mod tags;

use std::fs;
use std::path::Path;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use tokio::runtime::Builder;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;
use crate::common::mocks::github_not_found;
use crate::common::{SnapshotScope, Suite, TestRepo, cargo_manifest as manifest, demo_root};

/// A GitHub that contains no tag and no Release, so every version a plan has is
/// unpublished. Each tag in `never_asked` fails the test when the plan looks it
/// up.
pub(super) async fn github_without_releases(never_asked: &[&str]) -> MockServer {
    let server = MockServer::start().await;
    for tag in never_asked {
        Mock::given(method("GET"))
            .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
            .respond_with(github_not_found())
            .expect(0)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/acme/demo/git/ref/tags/.+$"))
        .respond_with(github_not_found())
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/acme/demo/releases/tags/.+$"))
        .respond_with(github_not_found())
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    server
}

/// Put `origin` on GitHub, with `origin/main` at HEAD.
pub(super) fn on_github(root: &Path) {
    common::git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    let head = common::git(root, &["rev-parse", "HEAD"]);
    common::git(root, &["update-ref", "refs/remotes/origin/main", &head]);
}

/// Run `status --github-output` and return what it wrote and its JSON report.
pub(super) fn plan_at_head(root: &Path, server: &MockServer) -> (String, serde_json::Value) {
    let out = root.join("github-output");
    let output = common::verctl()
        .current_dir(root)
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", server.uri())
        .args([
            "status",
            "--github-output",
            out.to_str().expect("utf-8"),
            "--format",
            "json",
        ])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        fs::read_to_string(&out).expect("output"),
        serde_json::from_slice(&output.stdout).expect("JSON"),
    )
}

pub(super) fn row(name: &str, version: &str, commit: &str) -> serde_json::Value {
    serde_json::json!({ "name": name, "version": version, "commit": commit })
}

/// Two packages whose versions different commits set, neither published, are
/// one plan at HEAD: the commit `A` set `core` and the commit `C` set `app`
/// both release from `C`.
#[tokio::test]
async fn packages_bumped_at_different_commits_are_planned_at_head() {
    let suite = Suite::new("status-packages-different-commits");
    let repo = TestRepo::init(suite.scenario("multi"));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: core
                path: core/Cargo.toml
                publisher: none
              - name: app
                path: app/Cargo.toml
                publisher: none
            tags:
              template: "{name}@{version}"
        "#},
    );
    for (package, version) in [("core", "0.3.0"), ("app", "0.2.0")] {
        repo.file(format!("{package}/Cargo.toml"), manifest(package, version));
    }
    let _ = repo.commit("chore: start");
    repo.file("core/Cargo.toml", manifest("core", "0.3.1"));
    let _ = repo.commit("chore(release): core 0.3.1");
    repo.file("app/Cargo.toml", manifest("app", "0.2.1"));
    let head = repo.commit("chore(release): app 0.2.1");
    on_github(repo.path());
    let server = github_without_releases(&[]).await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` when two packages were bumped on different commits")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_different_commits_planned_at_head", written);
    assert_eq!(
        report["unreleased"],
        serde_json::json!([row("core", "0.3.1", &head), row("app", "0.2.1", &head)])
    );
}

/// HEAD one commit past the commit that set the version, with the version
/// unpublished: the plan has the version at HEAD.
#[tokio::test]
async fn head_past_the_version_commit_plans_the_version_at_head() {
    let suite = Suite::new("status-head-past-version");
    let repo = TestRepo::init(suite.scenario("past"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    repo.file("Cargo.toml", manifest("demo", "0.4.5"));
    let _ = repo.commit("chore: start");
    repo.file("Cargo.toml", manifest("demo", "0.4.6"));
    let _ = repo.commit("chore(release): demo 0.4.6");
    repo.file("README", "later\n");
    let head = repo.commit("docs: later");
    on_github(repo.path());
    let server = github_without_releases(&[]).await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` when HEAD is past the version commit")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_head_past_version_commit", written);
    assert_eq!(
        report["unreleased"],
        serde_json::json!([row("demo", "0.4.6", &head)])
    );
}

/// A release tag at an older commit at the same version does not move the plan.
/// The commit `A` set `demo` to 0.4.6 and carries the tag, and no Release
/// exists.
/// HEAD is the commit `B` on top, so the plan has the version at `B`.
#[tokio::test]
async fn a_tag_at_an_older_commit_still_plans_head() {
    let suite = Suite::new("status-tag-older-commit");
    let repo = TestRepo::init(suite.scenario("tag-older"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    repo.file("Cargo.toml", manifest("demo", "0.4.5"));
    let _ = repo.commit("chore: start");
    repo.file("Cargo.toml", manifest("demo", "0.4.6"));
    let set = repo.commit("chore(release): demo 0.4.6");
    repo.file("README", "later\n");
    let head = repo.commit("docs: later");
    on_github(repo.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": "refs/tags/v0.4.6",
            "node_id": "R",
            "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v0.4.6",
            "object": {
                "type": "commit",
                "sha": set,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{set}")
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` when an older commit holds the tag with no Release")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_tag_older_commit_plans_head", written);
    assert_eq!(
        report["unreleased"],
        serde_json::json!([row("demo", "0.4.6", &head)])
    );
}

/// A target added after a release never reopens it: the commit `A` set
/// `demo` to 0.4.6 with no asset target, and its tag and published Release
/// exist there. HEAD `B` declares `linux-x64`, so the release is checked
/// against the config at `A`, which declares none, and nothing is pending.
#[tokio::test]
async fn a_target_added_after_the_release_does_not_reopen_it() {
    let suite = Suite::new("status-target-added-after-release");
    let repo = TestRepo::init(suite.scenario("target-added"));
    let config = indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
    "};
    let _ = common::write_config(repo.root(), config);
    repo.file("Cargo.toml", manifest("demo", "0.4.6"));
    let set = repo.commit("chore(release): demo 0.4.6");
    let _ = common::write_config(
        repo.root(),
        &formatdoc! {r#"
            {config}assets:
              build: ["true"]
              binary: out/{{bin}}
              linux-x64: {{}}
        "#},
    );
    let _ = repo.commit("ci: build a linux-x64 tarball");
    on_github(repo.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": "refs/tags/v0.4.6",
            "node_id": "R",
            "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v0.4.6",
            "object": {
                "type": "commit",
                "sha": set,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{set}")
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "html_url": "https://github.com/acme/demo/releases/tag/v0.4.6",
            "tag_name": "v0.4.6",
            "draft": false,
            "immutable": false,
            "assets": []
        })))
        .mount(&server)
        .await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` after adding a target post-release")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_target_added_after_release", written);
    assert_eq!(report["unreleased"], serde_json::json!([]));
}

#[test]
fn prepare_pr_preview_needs_no_auth_and_writes_nothing() {
    let suite = Suite::new("status-version-pr-preview");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_REF_NAME")
        .env_remove("GITHUB_BASE_REF")
        .args(["bump", "--pr", "--preview", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .description("`bump --pr --preview` output outside GitHub Actions")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(
        "status_version_pr_preview",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        root.read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#}
    );
    assert!(root.path().join(".changeset/bump.md").exists());
}

#[rstest]
#[case::short("short", &["-h"])]
#[case::long("long", &["--help"])]
#[case::bump_short("bump_short", &["bump", "-h"])]
fn help_has_short_and_long(#[case] name: &str, #[case] args: &[&str]) {
    let output = common::verctl().args(args).output().expect("spawn");
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .suffix(name)
        .description(format!("`ver {}` help output", args.join(" ")))
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("help", String::from_utf8_lossy(&output.stdout));
}

/// Recorded branch-rules payloads under `tests/testdata/rules/` decide the
/// reported enforcement level and gate status.
#[test]
fn status_names_enforcement_from_rules_fixtures() {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    insta::glob!("../testdata/rules", "*.json", |path| {
        let recorded = fs::read_to_string(path).expect("read rules fixture");
        let printed =
            runtime.block_on(tags::status_for_rules(Some("test"), tags::rules(&recorded)));
        insta::assert_snapshot!(printed);
    });
}
