use octocrab::Octocrab;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{select_release, write_draft_body_with};
use crate::{ReleaseRecord, Repo};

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

fn crab(uri: &str) -> Octocrab {
    Octocrab::builder()
        .base_uri(uri)
        .unwrap()
        .personal_token("t".to_owned())
        .build()
        .unwrap()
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
