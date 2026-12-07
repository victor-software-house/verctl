use indoc::indoc;
use verctl_core::stop::{Record, Stop};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::ReleaseList;
use super::releases::mount_forbidden_release_create;
use super::{
    NAME, OTHER, OWNER, PUBLISHED, TAG, crab, create_draft, create_tag_ref, declared, draft_by_id,
    draft_json, found, lightweight_tag, listed_releases, missing_release, missing_tag,
    no_releases_listed, publish_draft, release_json, repo, stable, with_assets,
};

/// `GET /releases/tags/{tag}` answers 404 for a draft, so the lookup reads
/// the list, and only an asset in state `uploaded` counts.
#[tokio::test]
async fn a_draft_is_found_through_the_release_list() {
    let server = MockServer::start().await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    missing_release().mount(&server).await;
    let mut other = release_json("main");
    other["tag_name"] = "v0.9.0".into();
    listed_releases(serde_json::json!([
        other,
        draft_json(&[
            ("app.pkg", "uploaded"),
            ("app_1.0.0_linux_x64.tar.gz", "starter")
        ])
    ]))
    .mount(&server)
    .await;
    let state =
        super::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
            .await
            .unwrap();
    assert!(
        state.release && state.draft && !state.immutable,
        "{state:?}"
    );
    assert_eq!(state.assets, ["app.pkg"]);
}

/// A tag with no Release opens a draft at HEAD, and no tag is created:
/// GitHub creates it when the draft is published.
#[tokio::test]
async fn a_missing_release_opens_a_draft_at_head_with_no_tag() {
    let server = MockServer::start().await;
    create_tag_ref().expect(0).mount(&server).await;
    create_draft().expect(1).mount(&server).await;
    let declared = declared();
    let id = super::open_draft_with(
        &crab(&server.uri()),
        &repo(),
        &with_assets(&declared),
        &super::DraftState::Missing,
    )
    .await
    .unwrap();
    assert_eq!(id, 1);
}

#[tokio::test]
async fn a_release_with_no_assets_is_published_at_once() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    no_releases_listed().mount(&server).await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "target_commitish": PUBLISHED
        })))
        .and(|request: &wiremock::Request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            body.get("draft").is_none()
        })
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json("main")))
        .expect(1)
        .mount(&server)
        .await;
    create_tag_ref().expect(0).mount(&server).await;
    let url = super::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        super::PackageUpload::Shipped,
    )
    .await
    .unwrap();
    assert!(url.contains(TAG), "{url}");
}

/// The update sends this run's title, notes and commit, so a draft
/// someone edited reads as this run would have written it.
#[tokio::test]
async fn a_draft_with_every_asset_uploaded_is_published() {
    let server = MockServer::start().await;
    draft_by_id(&[
        ("app.pkg", "uploaded"),
        ("app_1.0.0_linux_x64.tar.gz", "uploaded"),
    ])
    .mount(&server)
    .await;
    publish_draft()
        .and(body_partial_json(serde_json::json!({
            "name": TAG,
            "body": "notes",
            "target_commitish": PUBLISHED,
            "make_latest": "legacy"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(PUBLISHED)))
        .expect(1)
        .mount(&server)
        .await;
    let declared = declared();
    let url = super::publish_draft_with(&crab(&server.uri()), &repo(), &with_assets(&declared), 1)
        .await
        .unwrap();
    assert_eq!(
        url,
        format!("https://github.com/{OWNER}/{NAME}/releases/tag/{TAG}")
    );
}

#[tokio::test]
async fn a_candidate_draft_is_published_as_a_prerelease_that_is_never_the_latest() {
    let server = MockServer::start().await;
    draft_by_id(&[("app.pkg", "uploaded")]).mount(&server).await;
    Mock::given(method("PATCH"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/1")))
        .and(body_partial_json(serde_json::json!({
            "draft": false,
            "prerelease": true,
            "make_latest": "false"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(PUBLISHED)))
        .expect(1)
        .mount(&server)
        .await;
    let declared = ["app.pkg".to_owned()];
    let candidate = super::NewRelease {
        stage: super::Stage::Candidate,
        ..with_assets(&declared)
    };
    super::publish_draft_with(&crab(&server.uri()), &repo(), &candidate, 1)
        .await
        .unwrap();
}

/// Only an asset in state `uploaded` counts, and a draft that lacks one is
/// never published.
#[tokio::test]
async fn a_draft_missing_an_asset_is_not_published_and_names_what_it_lacks() {
    let server = MockServer::start().await;
    draft_by_id(&[
        ("app.pkg", "uploaded"),
        ("app_1.0.0_linux_x64.tar.gz", "starter"),
    ])
    .mount(&server)
    .await;
    publish_draft()
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let declared = declared();
    let error =
        super::publish_draft_with(&crab(&server.uri()), &repo(), &with_assets(&declared), 1)
            .await
            .unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains(&format!("{TAG} lacks app_1.0.0_linux_x64.tar.gz")),
        "{message}"
    );
}

#[tokio::test]
async fn an_untagged_draft_matching_the_title_at_head_is_reused_and_published_with_tag() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().mount(&server).await;
    let mut untagged = draft_json(&[("app.pkg", "uploaded")]);
    untagged["tag_name"] = "untagged-def8eb8b707145e629b3".into();
    untagged["name"] = "demo 0.4.0".into();
    listed_releases(serde_json::json!([untagged.clone()]))
        .mount(&server)
        .await;
    let super::ExistingRelease::DraftState(super::DraftState::AtHead(draft)) =
        super::read_release_with(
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
        panic!("expected untagged draft at HEAD to be reused");
    };
    assert_eq!(draft.id(), 1);
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/1")))
        .respond_with(ResponseTemplate::new(200).set_body_json(untagged))
        .mount(&server)
        .await;
    publish_draft()
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(PUBLISHED)))
        .expect(1)
        .mount(&server)
        .await;
    let declared = ["app.pkg".to_owned()];
    super::publish_draft_with(&crab(&server.uri()), &repo(), &with_assets(&declared), 1)
        .await
        .unwrap();
}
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
