use std::time::Duration;

use indoc::indoc;
use octocrab::service::middleware::retry::RetryConfig;
use verctl_core::stop::{Record, Stop};
use verctl_test_support::Suite;
use wiremock::matchers::{body_partial_json, header, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{Octocrab, ReleaseList, parse_remote, parse_slug};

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
    parse_remote("https://gitlab.com/acme/app.git").unwrap_err();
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

fn crab(uri: &str) -> Octocrab {
    Octocrab::builder()
        .personal_token("token".to_owned())
        .base_uri(uri)
        .unwrap()
        .build()
        .unwrap()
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
        stage: super::Stage::Stable,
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

#[tokio::test]
async fn a_release_never_made_has_no_tag_and_no_release() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    missing_release().expect(1).mount(&server).await;
    no_releases_listed().expect(1).mount(&server).await;
    let state =
        super::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
            .await
            .unwrap();
    assert_eq!(state, super::ReleaseState::default());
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
    let state =
        super::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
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
    let state =
        super::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
            .await
            .unwrap();
    assert!(
        state.release && !state.draft && state.immutable,
        "{state:?}"
    );
}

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

/// The draft as `GET /releases/{id}` returns it, containing `assets`.
fn draft_by_id(assets: &[(&str, &str)]) -> Mock {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/1")))
        .respond_with(ResponseTemplate::new(200).set_body_json(draft_json(assets)))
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
    let super::ExistingRelease::DraftState(draft @ super::DraftState::Stale(_)) =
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
    let state = super::release_state_for_with(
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
    let super::ExistingRelease::DraftState(draft @ super::DraftState::AtHead(_)) =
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
    let super::ExistingRelease::DraftState(draft @ super::DraftState::Stale(_)) =
        found(&server).await.unwrap()
    else {
        panic!("a stale draft");
    };
    assert_eq!(draft.uploaded(), Vec::<&str>::new());
}

/// GitHub can answer 404 for a tag a moment after the Release that created
/// it is published. A Release published at HEAD then counts as at HEAD.
#[tokio::test]
async fn a_release_published_at_head_before_its_tag_is_served_counts_as_published() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(PUBLISHED)))
        .mount(&server)
        .await;
    assert!(
        matches!(
            found(&server).await.unwrap(),
            super::ExistingRelease::Published(_)
        ),
        "published at HEAD"
    );
}

#[tokio::test]
async fn a_release_published_elsewhere_with_no_tag_fails() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(OTHER)))
        .mount(&server)
        .await;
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
    let id = super::open_draft_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        &super::DraftState::Stale(stale),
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
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
            "message": "Resource not accessible by integration",
            "documentation_url": "https://docs.github.com/rest/releases/releases#create-a-release"
        })))
        .mount(&server)
        .await;
    let error = super::open_draft_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        &super::DraftState::Missing,
    )
    .await
    .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("workflows: write"), "{message}");
    assert!(
        error.downcast_ref::<super::ReleaseRefused>().is_some(),
        "{message}"
    );
}

#[tokio::test]
async fn a_draft_at_head_is_used_as_it_is() {
    let server = MockServer::start().await;
    let draft = serde_json::from_value(draft_json(&[])).unwrap();
    let id = super::open_draft_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        &super::DraftState::AtHead(draft),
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
    super::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap();
    assert_eq!(reads_of_the_tag(&server).await, 2);
}

#[tokio::test]
async fn the_tag_proof_fails_after_five_404s() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    let error = super::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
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
    let error = super::prove_tag_with(&once, &repo(), TAG, PUBLISHED, &NO_WAIT)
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
    let error = super::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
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
    let found = super::find_release(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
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
        super::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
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
        super::release_state_with(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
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
    let found = super::find_release(&crab(&server.uri()), &repo(), TAG, &ReleaseList::default())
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
    let candidate = super::NewRelease {
        stage: super::Stage::Candidate,
        ..stable()
    };
    let url = super::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &candidate,
        super::PackageUpload::Shipped,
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

#[tokio::test]
async fn a_forbidden_release_names_the_workflows_permission() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    no_releases_listed().mount(&server).await;
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
            "message": "Resource not accessible by integration",
            "documentation_url": "https://docs.github.com/rest/releases/releases#create-a-release"
        })))
        .mount(&server)
        .await;
    let error = super::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        super::PackageUpload::Shipped,
    )
    .await
    .unwrap_err();
    let message = format!("{error:#}");
    insta::assert_snapshot!(message, @"
    GitHub refused to create v1.0.0 at aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa. When that commit's .github/workflows differ from the default branch, the Releases API also needs workflows: write, which GITHUB_TOKEN lacks; rerun verctl release at that commit with a token that has it: create GitHub release: GitHub: Resource not accessible by integration
    Documentation URL: https://docs.github.com/rest/releases/releases#create-a-release
    ");
    assert!(
        error.downcast_ref::<super::ReleaseRefused>().is_some(),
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
    let error = super::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        super::PackageUpload::Shipped,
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

#[tokio::test]
async fn existing_release_at_another_commit_fails() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    lightweight_tag(OTHER).mount(&server).await;
    let error = super::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        super::PackageUpload::Shipped,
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
    let url = super::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        super::PackageUpload::Skipped,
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
        let state = super::release_state_with(&crab, &repo(), tag, &list)
            .await
            .unwrap();
        assert_eq!(state, super::ReleaseState::default());
    }
}

/// An upload goes to the Release id the run has, and never looks the
/// tag up again, so a second draft with the same tag name is left alone.
#[tokio::test]
async fn an_upload_goes_to_the_drafts_id_when_two_drafts_share_the_tag() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let mut first = draft_json(&[]);
    first["id"] = 1.into();
    let mut second = draft_json(&[]);
    second["id"] = 2.into();
    listed_releases(serde_json::json!([first, second]))
        .expect(0)
        .mount(&server)
        .await;
    let mut draft = release_json(PUBLISHED);
    draft["id"] = 2.into();
    draft["draft"] = true.into();
    draft["upload_url"] =
        format!("{uri}/upload/repos/{OWNER}/{NAME}/releases/2/assets{{?name,label}}").into();
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/2")))
        .respond_with(ResponseTemplate::new(200).set_body_json(draft))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/upload/repos/{OWNER}/{NAME}/releases/2/assets"
        )))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "url": format!("{uri}/repos/{OWNER}/{NAME}/releases/assets/9"),
            "browser_download_url": format!("https://github.com/{OWNER}/{NAME}/releases/download/{TAG}/app.tar.gz"),
            "id": 9,
            "node_id": "A",
            "name": "app.tar.gz",
            "label": null,
            "state": "uploaded",
            "content_type": "application/gzip",
            "size": 7,
            "digest": null,
            "download_count": 0,
            "created_at": "2026-11-13T00:00:00Z",
            "updated_at": "2026-11-13T00:00:00Z",
            "uploader": null
        })))
        .expect(1)
        .mount(&server)
        .await;
    let url = super::upload_release_asset_with(
        &crab(&uri),
        &repo(),
        super::Target::Id { id: 2, tag: TAG },
        "app.tar.gz",
        bytes::Bytes::from_static(b"tarball"),
        &[Duration::ZERO; 2],
    )
    .await
    .unwrap();
    assert!(url.ends_with("/app.tar.gz"), "{url}");
}

#[tokio::test]
async fn asset_uploads_send_content_type_by_extension() {
    for (name, expected_type) in [
        ("app_1.0.0_linux_x64.tar.gz", "application/gzip"),
        ("app_1.0.0_macos_arm64.zip", "application/zip"),
        ("App.pkg", "application/octet-stream"),
        ("App.dmg", "application/x-apple-diskimage"),
        (
            "app_1.0.0_amd64.deb",
            "application/vnd.debian.binary-package",
        ),
        ("app-1.0.0.rpm", "application/x-rpm"),
        ("app-1.0.0.msi", "application/x-msi"),
        ("packslip.sigstore.json", "application/json"),
        ("app.tar.gz.sha256", "text/plain; charset=utf-8"),
        ("App.bin", "application/octet-stream"),
    ] {
        let server = MockServer::start().await;
        let uri = server.uri();
        let mut draft = release_json(PUBLISHED);
        draft["id"] = 2.into();
        draft["draft"] = true.into();
        draft["upload_url"] =
            format!("{uri}/upload/repos/{OWNER}/{NAME}/releases/2/assets{{?name,label}}").into();
        Mock::given(method("GET"))
            .and(path(format!("/repos/{OWNER}/{NAME}/releases/2")))
            .respond_with(ResponseTemplate::new(200).set_body_json(draft))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!(
                "/upload/repos/{OWNER}/{NAME}/releases/2/assets"
            )))
            .and(query_param("name", name))
            .and(header("content-type", expected_type))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "url": format!("{uri}/repos/{OWNER}/{NAME}/releases/assets/9"),
                "browser_download_url": format!("https://github.com/{OWNER}/{NAME}/releases/download/{TAG}/{name}"),
                "id": 9,
                "node_id": "A",
                "name": name,
                "label": null,
                "state": "uploaded",
                "content_type": expected_type,
                "size": 5,
                "digest": null,
                "download_count": 0,
                "created_at": "2026-11-13T00:00:00Z",
                "updated_at": "2026-11-13T00:00:00Z",
                "uploader": null
            })))
            .expect(1)
            .mount(&server)
            .await;
        let url = super::upload_release_asset_with(
            &crab(&uri),
            &repo(),
            super::Target::Id { id: 2, tag: TAG },
            name,
            bytes::Bytes::from_static(b"bytes"),
            &[Duration::ZERO; 2],
        )
        .await
        .unwrap();
        assert!(url.ends_with(&format!("/{name}")), "{name}: {url}");
    }
}

fn upload_target_json(uri: &str, assets: &serde_json::Value) -> Mock {
    let mut json = release_json("main");
    json["assets"] = assets.clone();
    json["upload_url"] =
        format!("{uri}/upload/repos/{OWNER}/{NAME}/releases/1/assets{{?name,label}}").into();
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json))
}

fn upload_refused(status: u16, body: serde_json::Value) -> Mock {
    Mock::given(method("POST"))
        .and(path(format!(
            "/upload/repos/{OWNER}/{NAME}/releases/1/assets"
        )))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
}

fn already_exists() -> serde_json::Value {
    serde_json::json!({
        "message": "Validation Failed",
        "errors": [{ "resource": "ReleaseAsset", "code": "already_exists", "field": "name" }],
        "documentation_url": "https://docs.github.com/rest/releases/assets#upload-a-release-asset"
    })
}

async fn upload(server: &MockServer) -> anyhow::Result<String> {
    super::upload_release_asset_with(
        &crab(&server.uri()),
        &repo(),
        super::Target::Tag(TAG),
        "app_1.0.0_linux_x64.tar.gz",
        bytes::Bytes::from_static(b"tarball"),
        &[Duration::ZERO; 2],
    )
    .await
}

#[tokio::test]
async fn an_asset_another_run_uploaded_is_already_done() {
    let server = MockServer::start().await;
    upload_target_json(
        &server.uri(),
        &serde_json::json!([
            { "name": "app_1.0.0_linux_x64.tar.gz", "state": "uploaded" }
        ]),
    )
    .mount(&server)
    .await;
    upload_refused(422, already_exists())
        .expect(0)
        .mount(&server)
        .await;
    assert_eq!(
        upload(&server).await.unwrap(),
        "already app_1.0.0_linux_x64.tar.gz"
    );
}

#[tokio::test]
async fn a_duplicate_waits_for_the_other_upload_to_finish() {
    let server = MockServer::start().await;
    // The read before the upload and the first read after the refusal see
    // the other run still sending.
    upload_target_json(
        &server.uri(),
        &serde_json::json!([
            { "name": "app_1.0.0_linux_x64.tar.gz", "state": "starter" }
        ]),
    )
    .up_to_n_times(2)
    .mount(&server)
    .await;
    upload_target_json(
        &server.uri(),
        &serde_json::json!([
            { "name": "app_1.0.0_linux_x64.tar.gz", "state": "uploaded" }
        ]),
    )
    .mount(&server)
    .await;
    upload_refused(422, already_exists()).mount(&server).await;
    assert_eq!(
        upload(&server).await.unwrap(),
        "already app_1.0.0_linux_x64.tar.gz"
    );
}

#[tokio::test]
async fn an_asset_whose_upload_broke_off_fails() {
    let server = MockServer::start().await;
    upload_target_json(
        &server.uri(),
        &serde_json::json!([
            { "name": "app_1.0.0_linux_x64.tar.gz", "state": "starter" }
        ]),
    )
    .mount(&server)
    .await;
    upload_refused(422, already_exists()).mount(&server).await;
    let error = upload(&server).await.unwrap_err();
    assert!(format!("{error:#}").contains(r#""starter""#), "{error:#}");
}

#[tokio::test]
async fn another_validation_failure_fails_the_upload() {
    let server = MockServer::start().await;
    upload_target_json(&server.uri(), &serde_json::json!([]))
        .mount(&server)
        .await;
    upload_refused(
        422,
        serde_json::json!({
            "message": "Validation Failed",
            "errors": [{ "resource": "ReleaseAsset", "code": "invalid", "field": "name" }]
        }),
    )
    .mount(&server)
    .await;
    let error = upload(&server).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("upload release asset"),
        "{error:#}"
    );
}

fn create_vendored_release() -> wiremock::MockBuilder {
    Mock::given(method("POST"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases")))
        .and(body_partial_json(serde_json::json!({
            "tag_name": TAG,
            "name": TAG,
            "body": "Built from upstream.",
            "target_commitish": PUBLISHED,
            "make_latest": "false"
        })))
}

async fn vendored_release(server: &MockServer) -> anyhow::Result<String> {
    super::ensure_vendored_release_with(
        &crab(&server.uri()),
        &repo(),
        TAG,
        "Built from upstream.",
        PUBLISHED,
    )
    .await
}

#[tokio::test]
async fn a_missing_vendored_release_is_created_and_not_made_latest() {
    let server = MockServer::start().await;
    missing_release().mount(&server).await;
    create_vendored_release()
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json(PUBLISHED)))
        .expect(1)
        .mount(&server)
        .await;
    let url = vendored_release(&server).await.unwrap();
    assert!(url.ends_with(&format!("/releases/tag/{TAG}")), "{url}");
}

#[tokio::test]
async fn an_existing_vendored_release_is_used_wherever_its_tag_points() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let url = vendored_release(&server).await.unwrap();
    assert!(url.contains(TAG), "{url}");
}

#[tokio::test]
async fn a_vendored_release_another_job_created_first_is_used() {
    let server = MockServer::start().await;
    missing_release().up_to_n_times(1).mount(&server).await;
    existing_release().mount(&server).await;
    create_vendored_release()
        .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
            "message": "Validation Failed",
            "errors": [{ "resource": "Release", "code": "already_exists", "field": "tag_name" }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let url = vendored_release(&server).await.unwrap();
    assert!(url.contains(TAG), "{url}");
}

async fn sha256_of(server: &MockServer, name: &str) -> anyhow::Result<String> {
    super::asset_sha256_with(&crab(&server.uri()), &repo(), TAG, name).await
}

#[tokio::test]
async fn the_checksum_is_the_digest_github_holds() {
    let server = MockServer::start().await;
    upload_target_json(
        &server.uri(),
        &serde_json::json!([
            { "name": "lib-1.0.0-linux-x64.tar.gz", "state": "uploaded", "digest": "sha256:abc123" }
        ]),
    )
    .mount(&server)
    .await;
    assert_eq!(
        sha256_of(&server, "lib-1.0.0-linux-x64.tar.gz")
            .await
            .unwrap(),
        "abc123"
    );
}

#[tokio::test]
async fn an_asset_without_a_digest_has_no_checksum() {
    let server = MockServer::start().await;
    upload_target_json(
        &server.uri(),
        &serde_json::json!([
            { "name": "lib-1.0.0-linux-x64.tar.gz", "state": "uploaded", "digest": null }
        ]),
    )
    .mount(&server)
    .await;
    let error = sha256_of(&server, "lib-1.0.0-linux-x64.tar.gz")
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("no SHA-256 digest"),
        "{error:#}"
    );
}

/// A request that carries no `Authorization` header.
struct Anonymous;

impl wiremock::Match for Anonymous {
    fn matches(&self, request: &wiremock::Request) -> bool {
        !request.headers.contains_key("authorization")
    }
}

/// The asset API redirects to storage, and the token stays with GitHub.
#[tokio::test]
async fn a_draft_asset_downloads_through_the_redirect_without_the_token() {
    let server = MockServer::start().await;
    let uri = server.uri();
    upload_target_json(
        &uri,
        &serde_json::json!([{
            "name": "app.tar.gz",
            "state": "uploaded",
            "url": format!("{uri}/repos/{OWNER}/{NAME}/releases/assets/9"),
            "digest": "sha256:abc123"
        }]),
    )
    .mount(&server)
    .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/assets/9")))
        .and(header("accept", "application/octet-stream"))
        .and(header("authorization", "Bearer token"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{uri}/storage/app.tar.gz")),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/storage/app.tar.gz"))
        .and(Anonymous)
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"tarball".to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    let suite = Suite::new("github-download");
    let dir = suite.scenario("ok");
    let saved = super::download_release_assets_with(
        &crab(&uri),
        "token",
        &repo(),
        TAG,
        &["app.tar.gz"],
        dir.path(),
    )
    .await
    .unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "app.tar.gz");
    assert_eq!(saved[0].sha256, "abc123");
    assert_eq!(dir.read_bytes("app.tar.gz"), b"tarball");
}

/// Storage that redirects again is refused: the client follows no
/// redirect, so a second 3xx body never becomes the asset.
#[tokio::test]
async fn a_second_redirect_fails_the_download() {
    let server = MockServer::start().await;
    let uri = server.uri();
    upload_target_json(
        &uri,
        &serde_json::json!([{
            "name": "app.tar.gz",
            "state": "uploaded",
            "url": format!("{uri}/repos/{OWNER}/{NAME}/releases/assets/9"),
            "digest": "sha256:abc123"
        }]),
    )
    .mount(&server)
    .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/assets/9")))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{uri}/storage/app.tar.gz")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/storage/app.tar.gz"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{uri}/elsewhere")),
        )
        .mount(&server)
        .await;
    let suite = Suite::new("github-download");
    let dir = suite.scenario("second-redirect");
    let error = super::download_release_assets_with(
        &crab(&uri),
        "token",
        &repo(),
        TAG,
        &["app.tar.gz"],
        dir.path(),
    )
    .await
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("unexpected status 302"),
        "{error:#}"
    );
    assert!(!dir.exists("app.tar.gz"));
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
    let url = super::close_pr_with(
        &crab(&server.uri()),
        &repo(),
        42,
        "Closing this Version PR: no pending fragments remain on `main` at abc123.",
    )
    .await
    .unwrap();
    assert_eq!(url, expected_url);
}
