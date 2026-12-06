use verctl::pending::Assets;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::fixtures::{
    TAG, TARBALL, Upload, crates, draft_full_release, draft_to_publish, first, listed, new_release,
    published_full_release, release, requests, sent, tag_after, tarballs, uploaded_asset,
};
use crate::common::mocks::{github_not_found as not_found, tag_ref};
use crate::common::{SnapshotScope, Suite, TestRepo, printed};

/// The run drafts the Release and uploads its asset, publishes `core` then
/// `app`, then publishes the draft at HEAD, and only then reads the tag. No
/// tag is created through the git refs API.
#[tokio::test]
async fn a_release_drafts_uploads_publishes_then_tags() {
    let suite = Suite::new("drafts-release-order");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Succeeds), ("app", Upload::Succeeds)],
        Assets::Include,
    );
    new_release(&server, &head, &[TARBALL]).await;
    let dir = tarballs(&suite, "assets", &[TARBALL]);
    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");
    let seen = requests(&server).await;
    let draft = first(&seen, "POST", "/repos/acme/demo/releases");
    let asset = first(&seen, "POST", "/upload/repos/acme/demo/releases/1/assets");
    let core = first(&seen, "GET", "/__upload/core");
    let app = first(&seen, "GET", "/__upload/app");
    let publish = first(&seen, "PATCH", "/repos/acme/demo/releases/1");
    let tag = format!("/repos/acme/demo/git/ref/tags/{TAG}");
    let proof = seen
        .iter()
        .rposition(|(by, to)| by == "GET" && *to == tag)
        .unwrap();
    assert!(
        draft < asset && asset < core && core < app && app < publish && publish < proof,
        "{seen:?}"
    );
    assert!(
        !sent(&seen, "POST", "/repos/acme/demo/git/refs"),
        "{seen:?}"
    );
    let received = server.received_requests().await.unwrap();
    let created: serde_json::Value = serde_json::from_slice(&received[draft].body).unwrap();
    assert_eq!(created["draft"], true, "{created}");
    assert_eq!(created["target_commitish"], head.as_str(), "{created}");
    let published: serde_json::Value = serde_json::from_slice(&received[publish].body).unwrap();
    assert_eq!(published["draft"], false, "{published}");
    assert_eq!(published["target_commitish"], head.as_str(), "{published}");
}

/// crates.io's 429 on the second crate stops the run with the draft containing
/// its asset: the draft is never published and no tag is created. The only
/// update writes the stop record into the draft's notes.
#[tokio::test]
async fn a_rate_limit_on_the_second_crate_leaves_the_draft_and_no_tag() {
    let suite = Suite::new("drafts-rate-limit");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Succeeds), ("app", Upload::RateLimited)],
        Assets::Include,
    );
    new_release(&server, &head, &[TARBALL]).await;
    let dir = tarballs(&suite, "assets", &[TARBALL]);
    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    the remote server responded with an error (status 429 Too Many Requests): Please try again after Fri, 13 Nov 2026 19:00:00 GMT or email help@crates.io
    ver: app@0.4.0: the registry's rate limit stopped the upload (try again after
    Fri, 13 Nov 2026 19:00:00 GMT). No tag exists until the draft Release is
    published, after the last upload. Rerun release then: it skips every crate the
    registry already lists.
    ");
    let seen = requests(&server).await;
    assert!(
        sent(&seen, "POST", "/upload/repos/acme/demo/releases/1/assets"),
        "{seen:?}"
    );
    assert!(sent(&seen, "GET", "/__upload/app"), "{seen:?}");
    assert!(
        !sent(&seen, "POST", "/repos/acme/demo/git/refs"),
        "{seen:?}"
    );
    let updates: Vec<serde_json::Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.method.as_str() == "PATCH")
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect();
    let [update] = updates.as_slice() else {
        panic!("one PATCH, the stop record: {updates:?}");
    };
    assert!(update.get("draft").is_none(), "{update}");
    assert_eq!(update["tag_name"], TAG, "{update}");
    let body = update["body"].as_str().unwrap();
    let record = body
        .lines()
        .find_map(|line| line.strip_prefix("<!-- verctl:stop "))
        .and_then(|rest| rest.strip_suffix(" -->"))
        .unwrap_or_else(|| panic!("no stop record in {body}"));
    let record: serde_json::Value = serde_json::from_str(record).unwrap();
    assert_eq!(
        record,
        serde_json::json!({
            "package": "app",
            "version": "0.4.0",
            "cause": "429 Too Many Requests",
            "retry_after": "Fri, 13 Nov 2026 19:00:00 GMT"
        })
    );
}

/// A rerun skips the crate the registry already lists, publishes the other
/// two in config order, then publishes the draft.
#[tokio::test]
async fn a_rerun_skips_every_crate_the_registry_lists() {
    let suite = Suite::new("drafts-rerun-skips");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[
            ("core", Upload::Succeeds),
            ("util", Upload::Listed),
            ("app", Upload::Succeeds),
        ],
        Assets::Skip,
    );
    new_release(&server, &head, &[]).await;
    let output = release(root.path(), &server, &[]);
    assert!(output.status.success(), "{output:?}");
    let seen = requests(&server).await;
    assert!(!sent(&seen, "GET", "/__upload/util"), "{seen:?}");
    let core = first(&seen, "GET", "/__upload/core");
    let app = first(&seen, "GET", "/__upload/app");
    let publish = first(&seen, "PATCH", "/repos/acme/demo/releases/1");
    assert!(core < app && app < publish, "{seen:?}");
}

/// A published Release at HEAD, its tag at HEAD, and every crate listed is
/// nothing to release: the run writes nothing.
#[tokio::test]
async fn a_finished_release_writes_nothing() {
    let suite = Suite::new("drafts-finished-writes-nothing");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed), ("app", Upload::Listed)],
        Assets::Skip,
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
    let output = release(root.path(), &server, &[]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nothing to release"), "{stdout}");
    let seen = requests(&server).await;
    assert!(
        !seen
            .iter()
            .any(|(by, _)| by == "POST" || by == "PATCH" || by == "DELETE"),
        "{seen:?}"
    );
}

/// A published Release whose tag names an older commit at the same version,
/// with the registries incomplete, fails before any upload, naming the tag and
/// both commits.
#[tokio::test]
async fn a_tag_on_another_commit_fails_before_any_upload() {
    let suite = Suite::new("drafts-tag-other-commit");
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
    let output = release(repo.path(), &server, &[]);
    assert!(!output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains(&format!("tag {TAG} names {older}, not HEAD {head}")),
        "{said}"
    );
    let seen = requests(&server).await;
    assert!(!sent(&seen, "GET", "/__upload/"), "{seen:?}");
    assert!(
        !seen
            .iter()
            .any(|(by, _)| by == "POST" || by == "PATCH" || by == "DELETE"),
        "{seen:?}"
    );
}

/// A draft at another commit contains tarballs built from other code, so it is
/// deleted and a draft is created at HEAD, which the run publishes.
#[tokio::test]
async fn a_stale_draft_is_deleted_and_created_again_at_head() {
    let suite = Suite::new("drafts-stale-deleted");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed)],
        Assets::Skip,
    );
    let uri = server.uri();
    let stale = "1111111111111111111111111111111111111111";
    tag_after(&server, TAG, &head, 2).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(not_found())
        .mount(&server)
        .await;
    listed(
        &server,
        serde_json::json!([draft_full_release(&uri, 1, TAG, stale, &[])]),
    )
    .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(draft_full_release(
            &uri,
            2,
            TAG,
            &head,
            &[],
        )))
        .expect(1)
        .mount(&server)
        .await;
    draft_to_publish(&server, 2, &head, &[]).await;
    let output = release(root.path(), &server, &[]);
    assert!(output.status.success(), "{output:?}");
    let seen = requests(&server).await;
    let deleted = first(&seen, "DELETE", "/repos/acme/demo/releases/1");
    let created = first(&seen, "POST", "/repos/acme/demo/releases");
    let published = first(&seen, "PATCH", "/repos/acme/demo/releases/2");
    assert!(deleted < created && created < published, "{seen:?}");
    let received = server.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&received[created].body).unwrap();
    assert_eq!(body["draft"], true, "{body}");
    assert_eq!(body["target_commitish"], head.as_str(), "{body}");
}

/// A declared tarball that is neither on the draft nor in `--assets-dir`
/// fails the run before it writes anything.
#[tokio::test]
async fn a_missing_tarball_fails_before_any_write() {
    let suite = Suite::new("drafts-missing-tarball");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Succeeds), ("app", Upload::Succeeds)],
        Assets::Include,
    );
    new_release(&server, &head, &[TARBALL]).await;
    let dir = tarballs(&suite, "assets", &[]);
    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(!output.status.success(), "{output:?}");
    SnapshotScope::new()
        .path(dir.path(), "<assets-dir>")
        .bind(|| {
            insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
            ver: --assets-dir <assets-dir> lacks
            core_0.4.0_linux_x64.tar.gz, which the release declares; build them with release
            asset, or pass --skip-assets to release without them
            ");
        });
    let seen = requests(&server).await;
    assert!(
        !seen
            .iter()
            .any(|(by, _)| by == "POST" || by == "PATCH" || by == "DELETE"),
        "{seen:?}"
    );
    assert!(!sent(&seen, "GET", "/__upload/"), "{seen:?}");
}

/// On a rerun the draft at HEAD already has the declared tarball, so an
/// empty `--assets-dir` is enough: nothing is uploaded, and the draft is
/// published.
#[tokio::test]
async fn a_draft_at_head_that_holds_every_tarball_needs_none_in_the_directory() {
    let suite = Suite::new("drafts-head-has-tarballs");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed)],
        Assets::Include,
    );
    let uri = server.uri();
    tag_after(&server, TAG, &head, 2).await;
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
    draft_to_publish(&server, 1, &head, &[TARBALL]).await;
    let dir = tarballs(&suite, "assets", &[]);
    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");
    let seen = requests(&server).await;
    assert!(!sent(&seen, "POST", "/"), "{seen:?}");
    first(&seen, "PATCH", "/repos/acme/demo/releases/1");
}

/// A mutable Release published at HEAD that lacks a declared tarball takes it
/// from `--assets-dir`: the run uploads it, opens no draft, and publishes
/// nothing.
#[tokio::test]
async fn a_mutable_published_release_takes_the_tarball_it_lacks() {
    let suite = Suite::new("drafts-mutable-takes-tarball");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed)],
        Assets::Include,
    );
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{TAG}")))
        .respond_with(tag_ref(TAG, &head))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_full_release(
                &uri,
                1,
                TAG,
                &head,
                &[],
            )),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_full_release(
                &uri,
                1,
                TAG,
                &head,
                &[],
            )),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/upload/repos/acme/demo/releases/1/assets"))
        .and(query_param("name", TARBALL))
        .respond_with(ResponseTemplate::new(201).set_body_json(uploaded_asset(&uri, TARBALL)))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tarballs(&suite, "assets", &[TARBALL]);
    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");
    let seen = requests(&server).await;
    first(&seen, "POST", "/upload/repos/acme/demo/releases/1/assets");
    assert!(
        !sent(&seen, "POST", "/repos/acme/demo/releases"),
        "{seen:?}"
    );
    assert!(!sent(&seen, "PATCH", "/"), "{seen:?}");
    assert!(!sent(&seen, "DELETE", "/"), "{seen:?}");
}
