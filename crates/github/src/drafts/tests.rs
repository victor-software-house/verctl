use ctl_core::forge::github::GitHubClient;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{finalize, open_draft_with, publish_draft_with, select_release, write_draft_body_with};
use crate::{DraftState, NewRelease, ReleaseRecord, Repo, Stage, client_with_base};

const OWNER: &str = "acme";
const NAME: &str = "demo";
const TAG: &str = "v0.2.0-rc.1";
const TITLE: &str = "demo 0.2.0-rc.1";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const STALE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn repo() -> Repo {
    Repo {
        owner: OWNER.to_owned(),
        name: NAME.to_owned(),
    }
}

fn crab(uri: &str) -> GitHubClient {
    client_with_base("t", uri)
}

fn draft_record(id: u64, tag_name: &str, name: Option<&str>, target: &str) -> ReleaseRecord {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "html_url": format!("https://github.com/{OWNER}/{NAME}/releases/tag/{tag_name}"),
        "tag_name": tag_name,
        "name": name,
        "target_commitish": target,
        "draft": true,
        "assets": [],
    }))
    .unwrap()
}

#[test]
fn select_release_prefers_draft_at_head_over_stale_duplicate() {
    let listed = vec![
        draft_record(1, TAG, Some(TITLE), STALE),
        draft_record(2, TAG, Some(TITLE), HEAD),
    ];
    let picked = select_release(&listed, TAG, Some(TITLE), Some(HEAD)).unwrap();
    assert_eq!(picked.id(), 2);
}

#[test]
fn select_release_falls_back_to_untagged_draft_matching_title() {
    let listed = vec![
        draft_record(
            1,
            "untagged-11111111111111111111",
            Some("other 1.0.0"),
            HEAD,
        ),
        draft_record(2, "untagged-22222222222222222222", Some(TITLE), STALE),
        draft_record(3, "untagged-33333333333333333333", Some(TITLE), HEAD),
    ];
    let picked = select_release(&listed, TAG, Some(TITLE), Some(HEAD)).unwrap();
    assert_eq!(picked.id(), 3);
}

#[test]
fn select_release_ignores_untagged_draft_when_title_differs_or_omitted() {
    let listed = vec![draft_record(
        1,
        "untagged-11111111111111111111",
        Some(TITLE),
        HEAD,
    )];
    assert!(select_release(&listed, TAG, None, Some(HEAD)).is_none());
    assert!(select_release(&listed, TAG, Some("demo 0.2.0-rc.2"), Some(HEAD)).is_none());
}

#[tokio::test]
async fn write_draft_body_preserves_tag_name_and_leaves_draft_unset() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/7")))
        .and(header("x-github-api-version", "2026-03-10"))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "body": "notes with stop record",
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 7,
            "node_id": "R",
            "url": format!("{}/repos/{OWNER}/{NAME}/releases/7", server.uri()),
            "html_url": format!("https://github.com/{OWNER}/{NAME}/releases/tag/untagged-7"),
            "assets_url": format!("{}/repos/{OWNER}/{NAME}/releases/7/assets", server.uri()),
            "upload_url": format!("{}/upload/repos/{OWNER}/{NAME}/releases/7/assets{{?name,label}}", server.uri()),
            "tarball_url": format!("https://api.github.com/repos/{OWNER}/{NAME}/tarball/{TAG}"),
            "zipball_url": format!("https://api.github.com/repos/{OWNER}/{NAME}/zipball/{TAG}"),
            "tag_name": TAG,
            "target_commitish": HEAD,
            "name": TITLE,
            "body": "notes with stop record",
            "draft": true,
            "prerelease": true,
            "created_at": "2026-12-03T00:00:00Z",
            "published_at": null,
            "assets": [],
        })))
        .expect(1)
        .mount(&server)
        .await;

    write_draft_body_with(
        &crab(&server.uri()),
        &repo(),
        TAG,
        7,
        "notes with stop record",
    )
    .await
    .unwrap();

    let requests = server.received_requests().await.unwrap();
    let payload: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(payload["tag_name"], TAG);
    assert_eq!(payload["body"], "notes with stop record");
    assert!(payload.get("draft").is_none(), "{payload}");
}

#[tokio::test]
async fn draft_api_errors_surface_context() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/7")))
        .respond_with(ResponseTemplate::new(500).set_body_string("delete boom"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/7")))
        .respond_with(ResponseTemplate::new(500).set_body_string("get boom"))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/7")))
        .respond_with(ResponseTemplate::new(500).set_body_string("patch boom"))
        .mount(&server)
        .await;

    let gh = client_with_base("ghp_draft_tok", &server.uri());
    let repo = repo();
    let stale = draft_record(7, TAG, Some(TITLE), STALE);
    let release = NewRelease {
        tag: TAG,
        name: TITLE,
        body: "notes",
        sha: HEAD,
        stage: Stage::Stable,
        assets: &[],
    };

    let delete_err = open_draft_with(&gh, &repo, &release, &DraftState::Stale(stale.clone()))
        .await
        .unwrap_err();
    insta::assert_snapshot!(
        format!("{delete_err:#}"),
        @"delete the draft release v0.2.0-rc.1 at bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb: GitHub API `repos_delete_release` failed with HTTP 500: delete boom"
    );

    let read_err = publish_draft_with(&gh, &repo, &release, 7)
        .await
        .unwrap_err();
    insta::assert_snapshot!(
        format!("{read_err:#}"),
        @"read the draft release v0.2.0-rc.1: GitHub API `repos_get_release` failed with HTTP 500: get boom"
    );

    let stop_err = write_draft_body_with(&gh, &repo, TAG, 7, "stop")
        .await
        .unwrap_err();
    insta::assert_snapshot!(
        format!("{stop_err:#}"),
        @"write the stop record into the draft release v0.2.0-rc.1: GitHub API `repos_update_release` failed with HTTP 500: patch boom"
    );

    let publish_err = finalize(&gh, &repo, &release, &stale).await.unwrap_err();
    insta::assert_snapshot!(
        format!("{publish_err:#}"),
        @"publish the draft release v0.2.0-rc.1: GitHub API `repos_update_release` failed with HTTP 500: patch boom"
    );
}
