use std::path::PathBuf;

use serde_json::{Value, json};
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::{OWNER_TOKEN, World};

/// Answers `body` once the marker file exists, and 404 before.
struct After {
    marker: PathBuf,
    body: ResponseTemplate,
}

impl Respond for After {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        if self.marker.exists() {
            self.body.clone()
        } else {
            ResponseTemplate::new(404)
        }
    }
}

/// `name` at `version` on crates.io from the start, in both the API and the
/// index, with `trustpub_only: true` by default (override with
/// [`allow_token_publishes`]).
pub(super) async fn live_on_crates_io(world: &World<'_>, name: &str, version: &str) {
    world.mark_live(name);
    known_on_crates_io(world, name, version).await;
}

/// `name` at `version` on crates.io once the stand-in `cargo` publishes it,
/// starting with `trustpub_only: false` as crates.io initializes new crates.
pub(super) async fn pending_on_crates_io(world: &World<'_>, name: &str, version: &str) {
    let owners = json!({
        "users": [{
            "id": 1,
            "login": "any-victor",
            "kind": "user",
            "url": "https://github.com/any-victor",
            "name": null,
        }]
    });
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/owners")))
        .respond_with(After {
            marker: world.marker(name),
            body: ResponseTemplate::new(200).set_body_json(owners),
        })
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}")))
        .respond_with(After {
            marker: world.marker(name),
            body: ResponseTemplate::new(200)
                .set_body_json(json!({ "crate": { "trustpub_only": false } })),
        })
        .with_priority(10)
        .mount(&world.api)
        .await;
    index_after_publish(world, name, version).await;
    newest_version(world, name, version).await;
}

/// `name` is on crates.io, with another version or none listed: its owners
/// and crate metadata (`trustpub_only: true`) answer from the start, and
/// `version` appears in the index once the stand-in `cargo` publishes it.
pub(super) async fn known_on_crates_io(world: &World<'_>, name: &str, version: &str) {
    let owners = json!({
        "users": [{
            "id": 1,
            "login": "any-victor",
            "kind": "user",
            "url": "https://github.com/any-victor",
            "name": null,
        }]
    });
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/owners")))
        .respond_with(ResponseTemplate::new(200).set_body_json(owners))
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .with_priority(10)
        .mount(&world.api)
        .await;
    index_after_publish(world, name, version).await;
    newest_version(world, name, version).await;
}

/// crates.io accepts `PATCH /crates/{name}` enabling `trustpub_only: true`
/// with the owner token.
pub(super) async fn accepts_trustpub_only(server: &MockServer, name: &str) {
    Mock::given(method("PATCH"))
        .and(path(format!("/crates/{name}")))
        .and(header("authorization", OWNER_TOKEN))
        .and(body_json(json!({ "crate": { "trustpub_only": true } })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .mount(server)
        .await;
}

/// The index lists `version` of `name` once its marker exists.
pub(super) async fn index_after_publish(world: &World<'_>, name: &str, version: &str) {
    let record = json!({ "name": name, "vers": version }).to_string();
    Mock::given(method("GET"))
        .and(path(format!("/{}/{}/{name}", &name[..2], &name[2..4])))
        .respond_with(After {
            marker: world.marker(name),
            body: ResponseTemplate::new(200).set_body_string(record),
        })
        .mount(&world.index)
        .await;
}

/// The newest version of `name`, which the registry proof reads as evidence,
/// came by a token.
pub(super) async fn newest_version(world: &World<'_>, name: &str, version: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/versions")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": [{ "num": version, "trustpub_data": null }],
            "meta": { "total": 1, "next_page": null },
        })))
        .mount(&world.api)
        .await;
}

/// `name` is not on crates.io: its metadata and owners are 404 for good.
pub(super) async fn absent(world: &World<'_>, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/owners")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&world.api)
        .await;
}

/// One trusted publisher entry as crates.io lists it.
pub(super) fn entry(owner: &str, repository: &str, workflow: &str, id: usize) -> Value {
    json!({
        "id": id,
        "crate": "demo",
        "repository_owner": owner,
        "repository_owner_id": 9,
        "repository_name": repository,
        "workflow_filename": workflow,
        "environment": null,
        "created_at": "2026-11-13T00:00:00Z",
    })
}

/// The entry `release trust` adds for `name`: this repository, `release.yml`,
/// and no environment.
pub(super) fn entry_body(name: &str) -> Value {
    json!({
        "github_config": {
            "crate": name,
            "repository_owner": "acme",
            "repository_name": "demo",
            "workflow_filename": "release.yml",
            "environment": null,
        }
    })
}

/// crates.io lists `entries` as the trusted publishers of `name`, to the
/// owner's token.
pub(super) async fn entries(server: &MockServer, name: &str, entries: Vec<Value>) {
    let total = entries.len();
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param("crate", name))
        .and(header("authorization", OWNER_TOKEN))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "github_configs": entries,
            "meta": { "total": total, "next_page": null },
        })))
        .mount(server)
        .await;
}

/// crates.io takes the entry for `name`, and only that exact body, plus
/// `PATCH /crates/{name}` enabling `trustpub_only`.
pub(super) async fn accepts(server: &MockServer, name: &str) {
    Mock::given(method("POST"))
        .and(path("/trusted_publishing/github_configs"))
        .and(header("authorization", OWNER_TOKEN))
        .and(body_json(entry_body(name)))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "github_config": entry("acme", "demo", "release.yml", 1),
        })))
        .mount(server)
        .await;
    accepts_trustpub_only(server, name).await;
}

/// GitHub answers 404 as it does for a tag or a Release it lacks.
pub(super) fn gh_not_found() -> ResponseTemplate {
    ResponseTemplate::new(404).set_body_json(json!({
        "message": "Not Found",
        "documentation_url": "https://docs.github.com",
    }))
}

/// A draft Release as GitHub returns it, complete enough for octocrab to read.
pub(super) fn draft_release_json(uri: &str, tag: &str, target: &str) -> Value {
    release_json(uri, tag, target, &json!(true))
}

/// A published Release as GitHub returns it, complete enough for octocrab to
/// read.
pub(super) fn published_release_json(uri: &str, tag: &str, target: &str) -> Value {
    release_json(uri, tag, target, &json!(false))
}

pub(super) fn release_json(uri: &str, tag: &str, target: &str, draft: &Value) -> Value {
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
        "target_commitish": target,
        "name": tag,
        "body": "notes",
        "draft": draft,
        "prerelease": false,
        "created_at": "2026-11-13T00:00:00Z",
        "published_at": null,
        "assets": [],
    })
}

/// GitHub has no tag and no Release for `tag`. It takes a new draft, id 1,
/// and the update that publishes it, and serves the tag at `head` once the
/// plan and the run have read it missing.
pub(super) async fn new_release(world: &World<'_>, tag: &str, head: &str) {
    let uri = world.github.uri();
    let server = &world.github;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(gh_not_found())
        .up_to_n_times(2)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": format!("refs/tags/{tag}"),
            "node_id": "R",
            "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{tag}"),
            "object": {
                "type": "commit",
                "sha": head,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{head}"),
            },
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{tag}")))
        .respond_with(gh_not_found())
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(draft_release_json(&uri, tag, head)))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(draft_release_json(&uri, tag, head)))
        .mount(server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_release_json(&uri, tag, head)),
        )
        .mount(server)
        .await;
}
