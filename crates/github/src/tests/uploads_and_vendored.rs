use std::time::Duration;

use verctl_test_support::Suite;
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    NAME, OWNER, PUBLISHED, TAG, crab, draft_json, existing_release, listed_releases,
    missing_release, release_json, repo,
};

/// An upload goes to the Release id the run has, and never looks the
/// tag up again, so a second draft with the same tag name is left alone.
async fn mount_draft_asset_upload(server: &MockServer, name: &str, content_type: &str, size: u64) {
    let uri = server.uri();
    let mut draft = release_json(PUBLISHED);
    draft["id"] = 2.into();
    draft["draft"] = true.into();
    draft["upload_url"] =
        format!("{uri}/upload/repos/{OWNER}/{NAME}/releases/2/assets{{?name,label}}").into();
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/releases/2")))
        .respond_with(ResponseTemplate::new(200).set_body_json(draft))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/upload/repos/{OWNER}/{NAME}/releases/2/assets"
        )))
        .and(query_param("name", name))
        .and(header("content-type", content_type))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "url": format!("{uri}/repos/{OWNER}/{NAME}/releases/assets/9"),
            "browser_download_url": format!("https://github.com/{OWNER}/{NAME}/releases/download/{TAG}/{name}"),
            "id": 9,
            "node_id": "A",
            "name": name,
            "label": null,
            "state": "uploaded",
            "content_type": content_type,
            "size": size,
            "digest": null,
            "download_count": 0,
            "created_at": "2026-11-13T00:00:00Z",
            "updated_at": "2026-11-13T00:00:00Z",
            "uploader": null
        })))
        .expect(1)
        .mount(server)
        .await;
}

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
    mount_draft_asset_upload(&server, "app.tar.gz", "application/gzip", 7).await;
    let url = crate::upload_release_asset_with(
        &crab(&uri),
        &repo(),
        crate::Target::Id { id: 2, tag: TAG },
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
        mount_draft_asset_upload(&server, name, expected_type, 5).await;
        let url = crate::upload_release_asset_with(
            &crab(&uri),
            &repo(),
            crate::Target::Id { id: 2, tag: TAG },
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
    crate::upload_release_asset_with(
        &crab(&server.uri()),
        &repo(),
        crate::Target::Tag(TAG),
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
    crate::ensure_vendored_release_with(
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
    crate::asset_sha256_with(&crab(&server.uri()), &repo(), TAG, name).await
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
    let saved = crate::download_release_assets_with(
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
    let error = crate::download_release_assets_with(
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
