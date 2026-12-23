use wiremock::matchers::{body_partial_json, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    NAME, OTHER, OWNER, PUBLISHED, TAG, crab, create_at_published_sha, draft_json,
    existing_release, found, lightweight_tag, listed_releases, missing_release, missing_tag,
    no_releases_listed, release_json, release_with_assets, repo, stable,
};
use crate::{ReleaseList, ReleaseState, release_state_with};

async fn mount_release_by_tag(server: &MockServer, target: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(target)))
        .mount(server)
        .await;
}

pub(super) async fn mount_forbidden_release_create(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
            "message": "Resource not accessible by integration",
            "documentation_url": "https://docs.github.com/rest/releases/releases#create-a-release"
        })))
        .mount(server)
        .await;
}

fn other_releases(count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|n| {
            let mut json = release_json("main");
            json["tag_name"] = format!("v0.0.{n}").into();
            json
        })
        .collect()
}

#[tokio::test]
async fn a_release_never_made_has_no_tag_and_no_release() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().expect(1).mount(&server).await;
    no_releases_listed().expect(1).mount(&server).await;
    let state = release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
        .await
        .unwrap();
    assert_eq!(state, ReleaseState::default());
}

#[tokio::test]
async fn a_finished_release_names_its_commit_and_assets() {
    let server = MockServer::start().await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    release_with_assets(&[
        ("app-darwin-arm64.tar.gz", "uploaded"),
        ("app-linux-x64.tar.gz", "uploaded"),
        ("app.pkg", "starter"),
    ])
    .mount(&server)
    .await;
    let state = release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
        .await
        .unwrap();
    assert_eq!(state.tag.as_deref(), Some(PUBLISHED));
    assert!(state.release);
    assert!(!state.draft);
    assert_eq!(
        state.assets,
        ["app-darwin-arm64.tar.gz", "app-linux-x64.tar.gz"]
    );
}

#[tokio::test]
async fn an_immutable_release_is_read_as_immutable() {
    let server = MockServer::start().await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    let mut json = release_json("main");
    json["immutable"] = true.into();
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json))
        .mount(&server)
        .await;
    let state = release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
        .await
        .unwrap();
    assert!(
        state.release && !state.draft && state.immutable,
        "{state:?}"
    );
}

/// A tag on another commit fails before any write, whatever its Release:
/// publishing a draft keeps an existing tag where it is.
#[tokio::test]
async fn a_tag_on_another_commit_fails_before_any_write() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    lightweight_tag(OTHER).mount(&server).await;
    listed_releases(serde_json::json!([draft_json(&[])]))
        .mount(&server)
        .await;
    let message = format!("{:#}", found(&server).await.unwrap_err());
    insta::assert_snapshot!(message, @"tag v1.0.0 names bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, not HEAD aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
}

/// GitHub can answer 404 for a tag a moment after the Release that created
/// it is published. A Release published at HEAD then counts as at HEAD.
#[tokio::test]
async fn a_release_published_at_head_before_its_tag_is_served_counts_as_published() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    mount_release_by_tag(&server, PUBLISHED).await;
    assert!(
        matches!(
            found(&server).await.unwrap(),
            crate::ExistingRelease::Published(_)
        ),
        "published at HEAD"
    );
}

#[tokio::test]
async fn a_release_published_elsewhere_with_no_tag_fails() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    mount_release_by_tag(&server, OTHER).await;
    let message = format!("{:#}", found(&server).await.unwrap_err());
    insta::assert_snapshot!(message, @"release v1.0.0 is published at bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, not HEAD aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, and GitHub serves no tag v1.0.0");
}

/// The list is read a page at a time, 100 to a page, until a Release has
/// the tag. Each mock answers only its own page.
#[tokio::test]
async fn the_release_list_is_read_page_by_page_until_the_tag_is_found() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(query_param("per_page", "100"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(other_releases(100)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(query_param("per_page", "100"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([draft_json(&[])])),
        )
        .expect(1)
        .mount(&server)
        .await;
    let found = crate::find_release(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
        .await
        .unwrap()
        .expect("the draft on page 2");
    assert!(found.draft);
}

/// A tag with no Release in a repository with many reads ten pages, then
/// counts as having none, instead of one request per page forever.
#[tokio::test]
async fn the_release_list_is_read_for_ten_pages_at_most() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .respond_with(ResponseTemplate::new(200).set_body_json(other_releases(100)))
        .expect(10)
        .mount(&server)
        .await;
    let found = crate::find_release(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
        .await
        .unwrap();
    assert!(found.is_none(), "{found:?}");
}

#[tokio::test]
async fn create_tags_the_published_commit_not_the_default_branch() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    no_releases_listed().mount(&server).await;
    create_at_published_sha().mount(&server).await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    let url = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        crate::PackageUpload::Shipped,
    )
    .await
    .unwrap();
    assert!(url.contains(TAG), "{url}");
}

#[tokio::test]
async fn a_candidate_release_is_a_prerelease_that_is_never_the_latest() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    no_releases_listed().mount(&server).await;
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "prerelease": true,
            "make_latest": "false"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json("main")))
        .mount(&server)
        .await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    let candidate = crate::NewRelease {
        stage: crate::Stage::Candidate,
        ..stable()
    };
    let url = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &candidate,
        crate::PackageUpload::Shipped,
    )
    .await
    .unwrap();
    assert!(url.contains(TAG), "{url}");
}

#[tokio::test]
async fn a_stable_release_sets_neither_prerelease_nor_latest() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    no_releases_listed().mount(&server).await;
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(|request: &wiremock::Request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            body.get("prerelease").is_none() && body.get("make_latest").is_none()
        })
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json("main")))
        .mount(&server)
        .await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    let url = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        crate::PackageUpload::Shipped,
    )
    .await
    .unwrap();
    assert!(url.contains(TAG), "{url}");
}

#[tokio::test]
async fn a_forbidden_release_names_the_workflows_permission() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    no_releases_listed().mount(&server).await;
    mount_forbidden_release_create(&server).await;
    let error = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        crate::PackageUpload::Shipped,
    )
    .await
    .unwrap_err();
    let message = format!("{error:#}");
    insta::assert_snapshot!(
        message,
        @r#"GitHub refused to create v1.0.0 at aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa. When that commit's .github/workflows differ from the default branch, the Releases API also needs workflows: write, which GITHUB_TOKEN lacks; rerun verctl release at that commit with a token that has it: create GitHub release: GitHub API `repos_create_release` failed with HTTP 403: {"documentation_url":"https://docs.github.com/rest/releases/releases#create-a-release","message":"Resource not accessible by integration"}"#
    );
    assert!(
        error.downcast_ref::<crate::ReleaseRefused>().is_some(),
        "{message}"
    );
}

#[tokio::test]
async fn create_fails_when_the_tag_lands_elsewhere() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    no_releases_listed().mount(&server).await;
    create_at_published_sha().mount(&server).await;
    lightweight_tag(OTHER).mount(&server).await;
    let error = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        crate::PackageUpload::Shipped,
    )
    .await
    .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"tag v1.0.0 names bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, not the published commit aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
}

#[tokio::test]
async fn existing_release_at_the_published_commit_is_ok() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    let url = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        crate::PackageUpload::Shipped,
    )
    .await
    .unwrap();
    assert!(url.contains(TAG), "{url}");
}

#[tokio::test]
async fn existing_release_at_another_commit_fails() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    lightweight_tag(OTHER).mount(&server).await;
    let error = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        crate::PackageUpload::Shipped,
    )
    .await
    .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"tag v1.0.0 names bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, not the published commit aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
}

#[tokio::test]
async fn existing_release_is_kept_when_nothing_under_it_shipped() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    lightweight_tag(OTHER).mount(&server).await;
    let url = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        crate::PackageUpload::Skipped,
    )
    .await
    .unwrap();
    assert!(url.contains(TAG), "{url}");
}

/// The lookups of one plan share the Releases list: two missing tags
/// read it once.
#[tokio::test]
async fn two_missing_tags_read_the_release_list_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_regex(format!(
            "^/repos/{OWNER}/{NAME}/git/ref/tags/.+$"
        )))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(format!(
            "^/repos/{OWNER}/{NAME}/releases/tags/.+$"
        )))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .expect(2)
        .mount(&server)
        .await;
    no_releases_listed().expect(1).mount(&server).await;
    let list = ReleaseList::default();
    let crab = crab(&server.uri());
    let first = release_state_with(&crab, &repo(), "v1.0.0", &list)
        .await
        .unwrap();
    let second = release_state_with(&crab, &repo(), "v2.0.0", &list)
        .await
        .unwrap();
    assert_eq!(first, ReleaseState::default());
    assert_eq!(second, ReleaseState::default());
}
