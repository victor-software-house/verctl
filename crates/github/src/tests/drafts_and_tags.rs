use std::time::Duration;

use indoc::indoc;
use octocrab::service::middleware::retry::RetryConfig;
use verctl_core::stop::{Record, Stop};
use wiremock::matchers::{body_partial_json, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::{Octocrab, ReleaseList};
use super::{
    NAME, OTHER, OWNER, PUBLISHED, TAG, annotated_tag, crab, create_at_published_sha, create_draft,
    draft_json, existing_release, found, lightweight_tag, listed_releases, missing_release,
    missing_tag, no_releases_listed, peeled_tag_object, release_json, repo, stable,
};

#[tokio::test]
async fn an_untagged_draft_at_another_commit_is_stale_even_when_the_tag_exists() {
    let server = MockServer::start().await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    missing_release().mount(&server).await;
    let mut stale = draft_json(&[("app.pkg", "uploaded")]);
    stale["tag_name"] = "untagged-def8eb8b707145e629b3".into();
    stale["name"] = "demo 0.4.0".into();
    stale["target_commitish"] = OTHER.into();
    listed_releases(serde_json::json!([stale]))
        .mount(&server)
        .await;
    let crate::ExistingRelease::DraftState(draft @ crate::DraftState::Stale(_)) =
        crate::read_release_with(
            &crab(&server.uri()),
            &repo(),
            TAG,
            Some("demo 0.4.0"),
            PUBLISHED,
            &ReleaseList::default(),
        )
        .await
        .unwrap()
    else {
        panic!("expected untagged draft at OTHER to be Stale");
    };
    assert_eq!(draft.uploaded(), Vec::<&str>::new());
}

#[tokio::test]
async fn release_state_for_reads_stop_record_and_assets_from_an_untagged_draft() {
    use indoc::indoc;
    use verctl_core::stop::{Record, Stop};

    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().mount(&server).await;
    let mut untagged = draft_json(&[("app.pkg", "uploaded")]);
    untagged["tag_name"] = "untagged-def8eb8b707145e629b3".into();
    untagged["name"] = "demo 0.4.0".into();
    untagged["body"] = indoc! {r#"
        notes

        <!-- verctl:stop {"package":"app","version":"0.4.0","cause":"429 Too Many Requests"} -->
    "#}
    .into();
    listed_releases(serde_json::json!([untagged]))
        .mount(&server)
        .await;
    let state = crate::release_state_for_with(
        &crab(&server.uri()),
        &repo(),
        TAG,
        Some("demo 0.4.0"),
        Some(PUBLISHED),
        &ReleaseList::default(),
    )
    .await
    .unwrap();
    assert!(state.draft);
    assert_eq!(state.assets, ["app.pkg"]);
    assert_eq!(
        state.stop,
        Record::Read(Stop::new("app", "0.4.0", "429 Too Many Requests", None))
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

#[tokio::test]
async fn a_draft_at_head_is_kept() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().mount(&server).await;
    listed_releases(serde_json::json!([draft_json(&[("app.pkg", "uploaded")])]))
        .mount(&server)
        .await;
    let crate::ExistingRelease::DraftState(draft @ crate::DraftState::AtHead(_)) =
        found(&server).await.unwrap()
    else {
        panic!("a draft at HEAD");
    };
    assert_eq!(draft.uploaded(), ["app.pkg"]);
}

/// A draft at a branch name, as one created with GitHub's default target,
/// is stale, and none of its assets count.
#[tokio::test]
async fn a_draft_at_another_commit_is_stale() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().mount(&server).await;
    let mut stale = draft_json(&[("app.pkg", "uploaded")]);
    stale["target_commitish"] = "main".into();
    listed_releases(serde_json::json!([stale]))
        .mount(&server)
        .await;
    let crate::ExistingRelease::DraftState(draft @ crate::DraftState::Stale(_)) =
        found(&server).await.unwrap()
    else {
        panic!("a stale draft");
    };
    assert_eq!(draft.uploaded(), Vec::<&str>::new());
}

async fn mount_release_by_tag(server: &MockServer, target: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(target)))
        .mount(server)
        .await;
}

async fn mount_forbidden_release_create(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
            "message": "Resource not accessible by integration",
            "documentation_url": "https://docs.github.com/rest/releases/releases#create-a-release"
        })))
        .mount(server)
        .await;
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

/// A stale draft is deleted before the draft at HEAD is created.
#[tokio::test]
async fn a_stale_draft_is_deleted_and_created_again_at_head() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/7")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    create_draft().expect(1).mount(&server).await;
    let mut stale = draft_json(&[]);
    stale["id"] = 7.into();
    stale["target_commitish"] = OTHER.into();
    let stale = serde_json::from_value(stale).unwrap();
    let id = crate::open_draft_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        &crate::DraftState::Stale(stale),
    )
    .await
    .unwrap();
    assert_eq!(id, 1);
    let methods: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.method.to_string())
        .collect();
    assert_eq!(methods, ["DELETE", "POST"]);
}

/// A 403 on the draft names the permission, and the run stops there,
/// before any upload.
#[tokio::test]
async fn a_forbidden_draft_names_the_workflows_permission() {
    let server = MockServer::start().await;
    mount_forbidden_release_create(&server).await;
    let error = crate::open_draft_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        &crate::DraftState::Missing,
    )
    .await
    .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("workflows: write"), "{message}");
    assert!(
        error.downcast_ref::<crate::ReleaseRefused>().is_some(),
        "{message}"
    );
}

#[tokio::test]
async fn a_draft_at_head_is_used_as_it_is() {
    let server = MockServer::start().await;
    let draft = serde_json::from_value(draft_json(&[])).unwrap();
    let id = crate::open_draft_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        &crate::DraftState::AtHead(draft),
    )
    .await
    .unwrap();
    assert_eq!(id, 1);
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

const NO_WAIT: [Duration; 4] = [Duration::ZERO; 4];

async fn reads_of_the_tag(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[tokio::test]
async fn the_tag_proof_reads_again_after_a_404() {
    let server = MockServer::start().await;
    missing_tag().up_to_n_times(1).mount(&server).await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    crate::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap();
    assert_eq!(reads_of_the_tag(&server).await, 2);
}

#[tokio::test]
async fn the_tag_proof_fails_after_five_404s() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    let error = crate::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"GitHub serves no tag v1.0.0 after 5 reads, though its Release is published; rerun release to read the tag again");
    assert_eq!(reads_of_the_tag(&server).await, 5);
}

/// Any error but a 404 fails at once. octocrab retries a 5xx itself, so
/// the client here makes one request per read.
#[tokio::test]
async fn the_tag_proof_fails_at_once_on_any_other_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/git/ref/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let once = Octocrab::builder()
        .personal_token("token".to_owned())
        .base_uri(server.uri())
        .unwrap()
        .add_retry_config(RetryConfig::None)
        .build()
        .unwrap();
    let error = crate::prove_tag_with(&once, &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains(&format!("read tag {TAG}")),
        "{error:#}"
    );
    assert_eq!(reads_of_the_tag(&server).await, 1);
}

#[tokio::test]
async fn the_tag_proof_fails_on_a_tag_at_another_commit() {
    let server = MockServer::start().await;
    lightweight_tag(OTHER).mount(&server).await;
    let error = crate::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"tag v1.0.0 names bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, not HEAD aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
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

/// A draft has no tag until it is published, so a missing tag still reads
/// the Releases, and a tagless draft is an incomplete release.
#[tokio::test]
async fn a_tagless_draft_is_an_incomplete_release() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().mount(&server).await;
    listed_releases(serde_json::json!([draft_json(&[("app.pkg", "uploaded")])]))
        .mount(&server)
        .await;
    let state =
        crate::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
            .await
            .unwrap();
    assert_eq!(state.tag, None);
    assert!(state.release && state.draft, "{state:?}");
    assert_eq!(state.assets, ["app.pkg"]);
}

/// A draft's stop record is read from its body, for `status` to show.
#[tokio::test]
async fn a_drafts_stop_record_is_read() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().mount(&server).await;
    let mut draft = draft_json(&[]);
    draft["body"] = indoc! {r#"
        notes

        <!-- verctl:stop {"package":"app","version":"1.0.0","cause":"429 Too Many Requests"} -->
    "#}
    .into();
    listed_releases(serde_json::json!([draft]))
        .mount(&server)
        .await;
    let state =
        crate::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
            .await
            .unwrap();
    assert_eq!(
        state.stop,
        Record::Read(Stop::new("app", "1.0.0", "429 Too Many Requests", None))
    );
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
    insta::assert_snapshot!(message, @"
    GitHub refused to create v1.0.0 at aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa. When that commit's .github/workflows differ from the default branch, the Releases API also needs workflows: write, which GITHUB_TOKEN lacks; rerun verctl release at that commit with a token that has it: create GitHub release: GitHub: Resource not accessible by integration
    Documentation URL: https://docs.github.com/rest/releases/releases#create-a-release
    ");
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

#[tokio::test]
async fn annotated_tag_peels_to_the_commit() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    annotated_tag().mount(&server).await;
    peeled_tag_object(PUBLISHED).mount(&server).await;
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
    for tag in ["v1.0.0", "v2.0.0"] {
        let state = crate::release_state_with(&crab, &repo(), tag, &list)
            .await
            .unwrap();
        assert_eq!(state, crate::ReleaseState::default());
    }
}
