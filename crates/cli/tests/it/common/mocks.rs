//! Shared GitHub and crates.io `wiremock` helpers for CLI integration tests.

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Standard GitHub REST 404 response.
pub(crate) fn github_not_found() -> ResponseTemplate {
    ResponseTemplate::new(404).set_body_json(json!({
        "message": "Not Found",
        "documentation_url": "https://docs.github.com",
    }))
}

/// Whether a mocked GitHub Release is still a draft or already published.
#[derive(Clone, Copy)]
pub(crate) enum DraftState {
    Draft,
    Published,
}

/// A full GitHub Release JSON payload for `acme/demo` at `tag` and `head`.
pub(crate) fn release_payload(uri: &str, tag: &str, state: DraftState, head: &str) -> Value {
    let draft = matches!(state, DraftState::Draft);
    json!({
        "url": format!("{uri}/repos/acme/demo/releases/1"),
        "html_url": format!("https://github.com/acme/demo/releases/tag/{tag}"),
        "assets_url": format!("{uri}/repos/acme/demo/releases/1/assets"),
        "upload_url": format!("{uri}/upload/repos/acme/demo/releases/1/assets{{?name,label}}"),
        "tarball_url": null,
        "zipball_url": null,
        "id": 1,
        "node_id": "R",
        "tag_name": tag,
        "target_commitish": head,
        "name": tag,
        "body": "notes",
        "draft": draft,
        "prerelease": false,
        "created_at": "2026-12-03T00:00:00Z",
        "published_at": null,
        "assets": [],
    })
}

/// A GitHub tag-ref response pointing `refs/tags/{tag}` at `head`.
pub(crate) fn tag_ref(tag: &str, head: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "ref": format!("refs/tags/{tag}"),
        "node_id": "R",
        "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{tag}"),
        "object": {
            "type": "commit",
            "sha": head,
            "url": format!("https://api.github.com/repos/acme/demo/git/commits/{head}"),
        }
    }))
}

/// Mount an empty GitHub Release lifecycle for `acme/demo` at `tag` and `head`:
/// two initial 404 tag checks followed by tag creation, draft open (`id = 1`),
/// draft read, and draft publish.
pub(crate) async fn mount_empty_release(server: &MockServer, tag: &str, head: &str) {
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(github_not_found())
        .up_to_n_times(2)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(tag_ref(tag, head))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{tag}")))
        .respond_with(github_not_found())
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_payload(
            &uri,
            tag,
            DraftState::Draft,
            head,
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_payload(
            &uri,
            tag,
            DraftState::Draft,
            head,
        )))
        .mount(server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_payload(
            &uri,
            tag,
            DraftState::Published,
            head,
        )))
        .mount(server)
        .await;
}

/// Override crates.io's `GET /crates/{name}` to report `trustpub_only: false`.
pub(crate) async fn allow_token_publishes(server: &MockServer, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "crate": { "trustpub_only": false } })),
        )
        .with_priority(1)
        .mount(server)
        .await;
}

/// Mount a 404 owners response so crates.io reports `name` as unknown.
pub(crate) async fn absent_from_crates_io(server: &MockServer, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/owners")))
        .respond_with(ResponseTemplate::new(404))
        .mount(server)
        .await;
}
