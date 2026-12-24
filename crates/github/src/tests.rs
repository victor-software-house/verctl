mod auto_merge;
mod drafts;
mod releases;
mod tags;
mod uploads;
mod vendored;

use ctl_core::forge::github::GitHubClient;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{ReleaseList, Stage, client_with_base, parse_remote, parse_slug};

#[test]
fn slug_and_remotes() {
    let expected = super::Repo {
        owner: "victor-software-house".into(),
        name: "verctl".into(),
    };
    assert_eq!(
        parse_slug("victor-software-house/verctl").unwrap(),
        expected
    );
    assert_eq!(
        parse_remote("https://github.com/victor-software-house/verctl.git").unwrap(),
        expected
    );
    assert_eq!(
        parse_remote("git@github.com:victor-software-house/verctl.git").unwrap(),
        expected
    );
    assert_eq!(
        parse_remote("ssh://git@github.com/victor-software-house/verctl.git").unwrap(),
        expected
    );
}

#[test]
fn pull_request_number_reads_only_a_pull_request_event() {
    assert_eq!(
        super::pull_request_number(r#"{"pull_request":{"number":187,"labels":[]}}"#),
        Some(187)
    );
    assert_eq!(super::pull_request_number("{}"), None);
    assert_eq!(super::pull_request_number("not json"), None);
    assert_eq!(
        super::pull_request_number(r#"{"issue":{"number":187}}"#),
        None
    );
}

#[test]
fn is_merge_group_reads_only_a_merge_group_event() {
    assert!(super::is_merge_group(
        r#"{"action":"checks_requested","merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-7-0000000000000000000000000000000000000001"}}"#
    ));
    assert!(!super::is_merge_group(r#"{"pull_request":{"number":7}}"#));
    assert!(!super::is_merge_group(r#"{"merge_group":null}"#));
    assert!(!super::is_merge_group("not json"));
}

#[test]
fn default_branch_of_reads_the_event_repository() {
    assert_eq!(
        super::default_branch_of(
            r#"{"pull_request":{"number":1},"repository":{"default_branch":"main"}}"#
        ),
        Some("main".to_owned())
    );
    assert_eq!(
        super::default_branch_of(r#"{"repository":{"default_branch":""}}"#),
        None
    );
    assert_eq!(super::default_branch_of("{}"), None);
    assert_eq!(super::default_branch_of("not json"), None);
}

async fn pull_author_from(head: serde_json::Value) -> super::PullAuthor {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/12")))
        .and(header("x-github-api-version", "2026-03-10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 12,
            "user": { "login": "octo", "type": "User" },
            "head": head
        })))
        .mount(&server)
        .await;
    super::pull_author_with(&crab(&server.uri()), &repo(), 12)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_fork_head_is_a_fork() {
    let author = pull_author_from(serde_json::json!({ "repo": { "full_name": "octo/app" } })).await;
    assert_eq!(author.login, "octo");
    assert_eq!(author.kind, "User");
    assert!(author.from_fork);
}

#[tokio::test]
async fn a_head_in_the_repository_is_not_a_fork() {
    let author = pull_author_from(serde_json::json!({
        "repo": { "full_name": format!("{OWNER}/{NAME}") }
    }))
    .await;
    assert!(!author.from_fork);
}

#[tokio::test]
async fn a_deleted_fork_is_a_fork() {
    let author = pull_author_from(serde_json::json!({ "repo": null })).await;
    assert!(author.from_fork);
}

#[test]
fn rejects_non_github() {
    let err = parse_remote("https://gitlab.com/acme/app.git").unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @"origin is not GitHub (gitlab.com)");
}

#[tokio::test]
async fn close_pr_comments_and_closes_pull_request() {
    let server = MockServer::start().await;
    let expected_url = format!("https://github.com/{OWNER}/{NAME}/pull/42");
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/issues/42/comments")))
        .and(body_partial_json(serde_json::json!({
            "body": "Closing this Version PR: no pending fragments remain on `main` at abc123."
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": 99
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!("/repos/{OWNER}/{NAME}/pulls/42")))
        .and(body_partial_json(serde_json::json!({
            "state": "closed"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 42,
            "state": "closed",
            "html_url": expected_url,
        })))
        .expect(1)
        .mount(&server)
        .await;
    let url = crate::close_pr_with(
        &crab(&server.uri()),
        &repo(),
        42,
        "Closing this Version PR: no pending fragments remain on `main` at abc123.",
    )
    .await
    .unwrap();
    assert_eq!(url, expected_url);
}
const OWNER: &str = "acme";

const NAME: &str = "app";

const TAG: &str = "v1.0.0";

const PUBLISHED: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

const TAG_OBJECT: &str = "cccccccccccccccccccccccccccccccccccccccc";

fn repo() -> super::Repo {
    super::Repo {
        owner: OWNER.into(),
        name: NAME.into(),
    }
}

fn crab(uri: &str) -> GitHubClient {
    client_with_base("token", uri)
}

fn missing_release() -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
}

/// `GET /releases`, the only listing that shows drafts. The lookup reads
/// it when `GET /releases/tags/{tag}` answers 404.
fn listed_releases(listed: serde_json::Value) -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .respond_with(ResponseTemplate::new(200).set_body_json(listed))
}

fn no_releases_listed() -> Mock {
    listed_releases(serde_json::json!([]))
}

fn existing_release() -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json("main")))
}

/// A draft that contains `assets`, each a name and the state GitHub
/// reports.
fn draft_json(assets: &[(&str, &str)]) -> serde_json::Value {
    let mut json = release_json(PUBLISHED);
    json["draft"] = true.into();
    json["html_url"] = format!("https://github.com/{OWNER}/{NAME}/releases/tag/untagged-1").into();
    json["assets"] = assets
        .iter()
        .map(|(name, state)| serde_json::json!({ "name": name, "state": state }))
        .collect();
    json
}

fn declared() -> Vec<String> {
    vec![
        "app.pkg".to_owned(),
        "app_1.0.0_linux_x64.tar.gz".to_owned(),
    ]
}

/// `stable()` with the assets `declared()` names.
fn with_assets(declared: &[String]) -> super::NewRelease<'_> {
    super::NewRelease {
        assets: declared,
        ..stable()
    }
}

fn create_tag_ref() -> Mock {
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/git/refs")))
        .and(body_partial_json(serde_json::json!({
            "ref": format!("refs/tags/{TAG}"),
            "sha": PUBLISHED
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "ref": format!("refs/tags/{TAG}"),
            "node_id": "R",
            "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/refs/tags/{TAG}"),
            "object": {
                "type": "commit",
                "sha": PUBLISHED,
                "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/commits/{PUBLISHED}")
            }
        })))
}

fn create_draft() -> Mock {
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "draft": true,
            "target_commitish": PUBLISHED
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(draft_json(&[])))
}

fn publish_draft() -> wiremock::MockBuilder {
    Mock::given(method("PATCH"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/1")))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "draft": false
        })))
}

fn create_at_published_sha() -> Mock {
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "target_commitish": PUBLISHED
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json("main")))
}

fn stable() -> super::NewRelease<'static> {
    super::NewRelease {
        tag: TAG,
        name: TAG,
        body: "notes",
        sha: PUBLISHED,
        stage: Stage::Stable,
        assets: &[],
    }
}

fn lightweight_tag(sha: &str) -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/git/ref/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": format!("refs/tags/{TAG}"),
            "node_id": "R",
            "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/refs/tags/{TAG}"),
            "object": {
                "type": "commit",
                "sha": sha,
                "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/commits/{sha}")
            }
        })))
}

fn annotated_tag() -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/git/ref/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": format!("refs/tags/{TAG}"),
            "node_id": "R",
            "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/refs/tags/{TAG}"),
            "object": {
                "type": "tag",
                "sha": TAG_OBJECT,
                "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/tags/{TAG_OBJECT}")
            }
        })))
}

fn peeled_tag_object(sha: &str) -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/git/tags/{TAG_OBJECT}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "node_id": "T",
            "tag": TAG,
            "sha": TAG_OBJECT,
            "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/tags/{TAG_OBJECT}"),
            "message": TAG,
            "object": {
                "type": "commit",
                "sha": sha,
                "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/git/commits/{sha}")
            }
        })))
}

fn release_json(target_commitish: &str) -> serde_json::Value {
    serde_json::json!({
        "url": format!("https://api.github.com/repos/{OWNER}/{NAME}/releases/1"),
        "html_url": format!("https://github.com/{OWNER}/{NAME}/releases/tag/{TAG}"),
        "assets_url": format!("https://api.github.com/repos/{OWNER}/{NAME}/releases/1/assets"),
        "upload_url": format!("https://uploads.github.com/repos/{OWNER}/{NAME}/releases/1/assets{{?name,label}}"),
        "tarball_url": format!("https://api.github.com/repos/{OWNER}/{NAME}/tarball/{TAG}"),
        "zipball_url": format!("https://api.github.com/repos/{OWNER}/{NAME}/zipball/{TAG}"),
        "id": 1,
        "node_id": "R",
        "tag_name": TAG,
        "target_commitish": target_commitish,
        "name": TAG,
        "body": "notes",
        "draft": false,
        "prerelease": false,
        "created_at": "2026-08-22T00:00:00Z",
        "published_at": "2026-08-22T00:00:00Z",
        "assets": []
    })
}

fn release_with_assets(assets: &[(&str, &str)]) -> Mock {
    let mut json = release_json("main");
    json["assets"] = assets
        .iter()
        .map(|(name, state)| serde_json::json!({ "name": name, "state": state }))
        .collect();
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json))
}

fn missing_tag() -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/git/ref/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
}

/// The draft as `GET /releases/{id}` returns it, containing `assets`.
fn draft_by_id(assets: &[(&str, &str)]) -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/1")))
        .respond_with(ResponseTemplate::new(200).set_body_json(draft_json(assets)))
}

async fn found(server: &MockServer) -> anyhow::Result<super::ExistingRelease> {
    super::read_release_with(
        &crab(&server.uri()),
        &repo(),
        TAG,
        None,
        PUBLISHED,
        &ReleaseList::default(),
    )
    .await
}
