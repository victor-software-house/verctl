//! `release bootstrap` and `release trust` through the binary, against a
//! recorded crates.io, a stand-in `cargo`, and a recorded GitHub.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "fixture setup unwraps; a broken fixture fails the test"
)]

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, fs};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::common::mocks::allow_token_publishes;
use crate::common::{self, Root, SnapshotScope, Suite, TestRepo, off_actions, printed, raw_output};

/// The owner's token, which the entry requests carry as `Authorization`.
const OWNER_TOKEN: &str = "t0ken";

/// Both tokens a real `release bootstrap` needs.
const BOTH: [(&str, &str); 2] = [
    ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
    ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
];

/// Everything a test talks to: the repository, a `cargo` that records its
/// calls, and one server each for the crates.io API, its index, and GitHub.
struct World<'suite> {
    repo: TestRepo<'suite>,
    tools: Root<'suite>,
    api: MockServer,
    index: MockServer,
    github: MockServer,
}

/// Decode the crate name from a Cargo binary-framed `PUT /crates/new` request.
fn uploaded_crate_name(body: &[u8]) -> String {
    let len_bytes: [u8; 4] = body[..4].try_into().unwrap();
    let json_len = usize::try_from(u32::from_le_bytes(len_bytes)).unwrap();
    let meta: Value = serde_json::from_slice(&body[4..4 + json_len]).unwrap();
    meta["name"].as_str().unwrap().to_owned()
}

/// Default `PUT /crates/new` responder: records the `Authorization` token in
/// `tokens.log`, marks `<name>.up` so the sparse index lists the crate, and
/// returns `200 OK` with empty warnings.
struct PublishResponder {
    tools: PathBuf,
}

impl PublishResponder {
    fn record_and_accept(&self, request: &Request) -> ResponseTemplate {
        let name = uploaded_crate_name(&request.body);
        let token = request
            .headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.tools.join("tokens.log"))
            .unwrap();
        writeln!(log, "{name} {token}").unwrap();
        fs::File::create(self.tools.join(format!("{name}.up"))).unwrap();
        ResponseTemplate::new(200).set_body_json(json!({
            "warnings": {
                "invalid_categories": [],
                "invalid_badges": [],
                "other": []
            }
        }))
    }
}

impl Respond for PublishResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        self.record_and_accept(request)
    }
}

impl<'suite> World<'suite> {
    async fn new(suite: &'suite Suite) -> Self {
        let tools = suite.scenario("tools");
        let api = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/crates/new"))
            .respond_with(PublishResponder {
                tools: tools.path().to_path_buf(),
            })
            .with_priority(10)
            .mount(&api)
            .await;
        Self {
            repo: TestRepo::init(suite.scenario("repo")),
            tools,
            api,
            index: MockServer::start().await,
            github: MockServer::start().await,
        }
    }

    fn root(&self) -> &Root<'suite> {
        self.repo.root()
    }

    fn repo(&self) -> &Path {
        self.repo.path()
    }

    fn commit(&self, subject: &str) -> String {
        self.repo.commit(subject)
    }

    /// The file whose presence marks `name` as published.
    fn marker(&self, name: &str) -> PathBuf {
        self.tools.path().join(format!("{name}.up"))
    }

    /// Touch the marker file for `name` so the mock index and API treat it as
    /// already published.
    fn mark_live(&self, name: &str) {
        self.tools.file(format!("{name}.up"), "");
    }

    /// The arguments of each `cargo` call that was not `cargo metadata`.
    fn cargo_calls(&self) -> Vec<String> {
        fs::read_to_string(self.tools.path().join("cargo.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Each upload with the registry token its publisher got, as
    /// `<crate> <token>`, sorted.
    fn token_calls(&self) -> Vec<String> {
        let mut calls: Vec<String> = fs::read_to_string(self.tools.path().join("tokens.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();
        calls.sort();
        calls
    }

    /// A `cargo` first on `PATH`: `metadata` runs the real binary.
    /// `package` logs the call and runs real `cargo package --no-verify
    /// --allow-dirty` without `--locked` (test fixtures carry no `Cargo.lock`)
    /// so `verctl` uploads a real `.crate` tarball to the mock API.
    /// Any other subcommand logs and marks the crate as published.
    fn fake_cargo(&self) {
        let real = env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
        let tools = self.tools.path().display().to_string();
        let script = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/first_publish/fake-cargo.sh"
        ))
        .replace("__REAL__", &real)
        .replace("__TOOLS__", &tools);
        let cargo = self.tools.file("bin/cargo", script);
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Standalone crates, each a package at `<name>/Cargo.toml`, committed as the
/// tip of `main`.
fn standalone(root: &Root<'_>, crates: &[(&str, &str)]) {
    let packages: String = crates
        .iter()
        .map(|(name, _)| {
            formatdoc! {"
                - name: {name}
                  path: {name}/Cargo.toml
            "}
        })
        .collect();
    let _ = common::write_config(
        root,
        &formatdoc! {"
            packages:
            {packages}"
        },
    );
    for (name, version) in crates {
        root.file(format!("{name}/src/lib.rs"), "");
        root.file(
            format!("{name}/Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version = "{version}"
                edition = "2024"
            "#},
        );
    }
    common::on_default_branch(root);
}

/// A virtual workspace, one package `demo` at `Cargo.toml`, whose members
/// share the version `0.7.0`, committed as the tip of `main`.
fn workspace(root: &Root<'_>, members: &[&str]) {
    let _ = common::write_config(
        root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.7.0

            - First.
        "},
    );
    let listed = members
        .iter()
        .map(|name| format!(r#""{name}""#))
        .collect::<Vec<_>>()
        .join(", ");
    root.file(
        "Cargo.toml",
        formatdoc! {r#"
            [workspace]
            resolver = "3"
            members = [{listed}]

            [workspace.package]
            version = "0.7.0"
            edition = "2024"
        "#},
    );
    for name in members {
        root.file(format!("{name}/src/lib.rs"), "");
        root.file(
            format!("{name}/Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version.workspace = true
                edition.workspace = true
            "#},
        );
    }
    common::on_default_branch(root);
}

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
async fn live_on_crates_io(world: &World<'_>, name: &str, version: &str) {
    world.mark_live(name);
    known_on_crates_io(world, name, version).await;
}

/// `name` at `version` on crates.io once the stand-in `cargo` publishes it,
/// starting with `trustpub_only: false` as crates.io initializes new crates.
async fn pending_on_crates_io(world: &World<'_>, name: &str, version: &str) {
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
async fn known_on_crates_io(world: &World<'_>, name: &str, version: &str) {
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
async fn accepts_trustpub_only(server: &MockServer, name: &str) {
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
async fn index_after_publish(world: &World<'_>, name: &str, version: &str) {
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
async fn newest_version(world: &World<'_>, name: &str, version: &str) {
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
async fn absent(world: &World<'_>, name: &str) {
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
fn entry(owner: &str, repository: &str, workflow: &str, id: usize) -> Value {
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
fn entry_body(name: &str) -> Value {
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
async fn entries(server: &MockServer, name: &str, entries: Vec<Value>) {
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
async fn accepts(server: &MockServer, name: &str) {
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

/// `release <step> <extra...>` in the world's repository, with the stand-in
/// `cargo` first on `PATH`, the API at the world's servers, and `envs` set.
fn run(world: &World<'_>, step: &str, envs: &[(&str, &str)], extra: &[&str]) -> Output {
    let mut command = base(world, envs);
    command
        .args(["--format", "json", "--color", "never", "release", step])
        .args(extra)
        .args(["--crates-io-api", &world.api.uri()]);
    if step == "bootstrap" {
        command.args(["--crates-io-index", &world.index.uri()]);
    }
    command.output().unwrap()
}

/// `release <extra...>`, the run itself, in the world's repository, reading
/// both crates.io servers.
fn release(world: &World<'_>, envs: &[(&str, &str)], extra: &[&str]) -> Output {
    let mut command = base(world, envs);
    command
        .args(["--format", "json", "--color", "never", "release"])
        .args(extra)
        .args(["--crates-io-api", &world.api.uri()])
        .args(["--crates-io-index", &world.index.uri()]);
    command.output().unwrap()
}

/// verctl in the world's repository, with the stand-in `cargo` first on
/// `PATH`, GitHub at the world's server, and `envs` set.
fn base(world: &World<'_>, envs: &[(&str, &str)]) -> Command {
    let path = format!(
        "{}:{}",
        world.tools.path().join("bin").display(),
        env::var("PATH").unwrap_or_default()
    );
    let mut command = off_actions();
    command
        .current_dir(world.repo())
        .env("PATH", path)
        .env("GITHUB_API_URL", world.github.uri())
        .env("COLUMNS", "400")
        .envs(envs.iter().copied());
    command
}

fn trust(world: &World<'_>, envs: &[(&str, &str)], extra: &[&str]) -> Output {
    run(world, "trust", envs, extra)
}

fn bootstrap(world: &World<'_>, envs: &[(&str, &str)], extra: &[&str]) -> Output {
    run(world, "bootstrap", envs, extra)
}

/// The rows of a report that printed JSON on stdout.
fn rows(output: &Output) -> Vec<Value> {
    assert!(output.status.success(), "{}", printed(output));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    report["crates"].as_array().unwrap().clone()
}

/// The method and path of each request `server` got.
async fn received(server: &MockServer) -> Vec<(String, String)> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| (request.method.to_string(), request.url.path().to_owned()))
        .collect()
}

/// No request at all, as [`received`] reports it.
fn no_requests() -> Vec<(String, String)> {
    Vec::new()
}

/// How many requests of `method` `server` got.
async fn count(server: &MockServer, method: &str) -> usize {
    received(server)
        .await
        .iter()
        .filter(|(sent, _)| sent == method)
        .count()
}

/// The notices of `check` that a report's release proof contains for crate
/// `name`.
fn proof_notices<'a>(report: &'a Value, check: &str, name: &str) -> Vec<&'a Value> {
    let prefix = format!("{name}: ");
    report["proof"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| {
            row["row"] == "notice"
                && row["check"] == check
                && row["message"]
                    .as_str()
                    .is_some_and(|message| message.starts_with(&prefix))
        })
        .collect()
}

/// Fail unless every request `server` got was a read, so a dry run opened no
/// draft, uploaded nothing and made no tag.
async fn assert_only_reads(server: &MockServer) {
    let seen = received(server).await;
    assert!(seen.iter().all(|(sent, _)| sent == "GET"), "{seen:?}");
}

/// A crate with no entry gets one `POST` with the exact body.
#[tokio::test]
async fn trust_adds_a_missing_entry() {
    let suite = Suite::new("first-publish-trust-adds-missing");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(&world.api, "demo", Vec::new()).await;
    accepts(&world.api, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(rows(&output), [json!({ "name": "demo", "state": "added" })]);
    assert_eq!(count(&world.api, "POST").await, 1);
}

/// An entry that names the repository and the workflow is left alone, and a
/// second run sends no `POST`.
#[tokio::test]
async fn trust_leaves_a_matching_entry() {
    let suite = Suite::new("first-publish-trust-leaves-matching");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(
        &world.api,
        "demo",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(
        rows(&output),
        [json!({ "name": "demo", "state": "already-set" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// An entry for another repository stays, and this repository's entry is
/// added beside it: no `DELETE` and no `PATCH` is sent.
#[tokio::test]
async fn trust_adds_beside_a_foreign_entry() {
    let suite = Suite::new("first-publish-trust-beside-foreign");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(
        &world.api,
        "demo",
        vec![entry("other", "tool", "release.yml", 1)],
    )
    .await;
    accepts(&world.api, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(rows(&output), [json!({ "name": "demo", "state": "added" })]);
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "DELETE").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 0);
}

/// `--dry-run` lists the entry it would add and sends no `POST`.
#[tokio::test]
async fn trust_dry_run_sends_no_post() {
    let suite = Suite::new("first-publish-trust-dry-run");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(&world.api, "demo", Vec::new()).await;
    let output = trust(
        &world,
        &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)],
        &["--dry-run"],
    );
    assert_eq!(
        rows(&output),
        [json!({ "name": "demo", "state": "would-add" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// A crate that contains 5 entries, none of them this repository's, fails
/// naming the crate and the limit, and sends no `POST` for it.
#[tokio::test]
async fn trust_fails_a_crate_at_the_limit() {
    let suite = Suite::new("first-publish-trust-at-limit");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    let foreign = (1..=5)
        .map(|id| entry("other", &format!("tool-{id}"), "release.yml", id))
        .collect();
    entries(&world.api, "demo", foreign).await;
    accepts(&world.api, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "crates": [
        {
          "name": "demo",
          "state": "failed",
          "message": "demo: has 5 trusted publisher entries, the crates.io limit of 5, and none names acme/demo and release.yml; remove one on crates.io"
        }
      ]
    }
    "#);
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// Without `VERCTL_OWNER_TOKEN` it fails naming the variable and sends no
/// request, a dry run included.
#[tokio::test]
async fn trust_needs_the_owner_token() {
    let suite = Suite::new("first-publish-trust-needs-token");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    for extra in [&[][..], &["--dry-run"][..]] {
        let output = trust(&world, &[], extra);
        assert!(!output.status.success(), "{}", printed(&output));
        assert!(
            printed(&output).contains("VERCTL_OWNER_TOKEN"),
            "{}",
            printed(&output)
        );
    }
    assert_eq!(received(&world.api).await, no_requests());
}

/// A crate crates.io lacks fails with the bootstrap that publishes it, and
/// the crates after it are still handled.
#[tokio::test]
async fn trust_fails_a_missing_crate() {
    let suite = Suite::new("first-publish-trust-missing-crate");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    absent(&world, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert!(!output.status.success(), "{}", printed(&output));
    let text = printed(&output);
    assert!(
        text.contains("demo: missing from crates.io; run `verctl release bootstrap demo`"),
        "{text}"
    );
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// GitHub answers 404 as it does for a tag or a Release it lacks.
fn gh_not_found() -> ResponseTemplate {
    ResponseTemplate::new(404).set_body_json(json!({
        "message": "Not Found",
        "documentation_url": "https://docs.github.com",
    }))
}

/// A draft Release as GitHub returns it, complete enough for octocrab to read.
fn draft_release_json(uri: &str, tag: &str, target: &str) -> Value {
    release_json(uri, tag, target, &json!(true))
}

/// A published Release as GitHub returns it, complete enough for octocrab to
/// read.
fn published_release_json(uri: &str, tag: &str, target: &str) -> Value {
    release_json(uri, tag, target, &json!(false))
}

fn release_json(uri: &str, tag: &str, target: &str, draft: &Value) -> Value {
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
async fn new_release(world: &World<'_>, tag: &str, head: &str) {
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

/// The body of the first request with `method` to `path` that `server` got.
async fn body_of(server: &MockServer, method: &str, path: &str) -> Value {
    let requests = server.received_requests().await.unwrap();
    let request = requests
        .iter()
        .find(|request| request.method.as_str() == method && request.url.path() == path)
        .unwrap_or_else(|| panic!("no {method} {path}"));
    serde_json::from_slice(&request.body).unwrap()
}

/// The report of a run that printed JSON on stdout.
fn report(output: &Output) -> Value {
    assert!(output.status.success(), "{}", printed(output));
    serde_json::from_slice(&output.stdout).unwrap()
}

/// With both tokens set, `--new` creates the missing member with the
/// registry token and uploads the listed crate's other member with the
/// trusted one, notes the creation, and passes the proof with a notice.
#[tokio::test]
async fn new_run_creates_a_missing_member_with_the_registry_token() {
    let suite = Suite::new("first-publish-new-creates-missing");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--new"],
    );
    let report = report(&output);
    assert_eq!(
        world.token_calls(),
        ["demo-cli r3gistry", "demo-core trust3d"]
    );
    let created = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "demo-cli")
        .unwrap();
    assert_eq!(created["note"], "created with the registry token");
    assert_eq!(
        proof_notices(&report, "registry", "demo-cli"),
        Vec::<&Value>::new()
    );
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// A standalone package at `0.0.0` that crates.io lacks joins the plan under
/// `--new`: it is uploaded with the registry token, and the draft
/// Release publishes last and creates tag `v0.0.0`.
#[tokio::test]
async fn new_run_plans_a_new_standalone_package() {
    let suite = Suite::new("first-publish-new-standalone");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--new"],
    );
    let report = report(&output);
    assert_eq!(world.token_calls(), ["demo r3gistry"]);
    assert_eq!(report["packages"][0]["name"], "demo");
    assert_eq!(
        report["packages"][0]["note"],
        "created with the registry token"
    );
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(draft["draft"], true, "{draft}");
    let published = body_of(&world.github, "PATCH", "/repos/acme/demo/releases/1").await;
    assert_eq!(published["tag_name"], "v0.0.0", "{published}");
    assert_eq!(published["draft"], false, "{published}");
    assert_eq!(count(&world.github, "POST").await, 1);
}

/// A `0.0.0` crates.io lists, with no tag, is planned without the flag: no
/// upload runs, and the run publishes its draft, which creates the tag.
#[tokio::test]
async fn a_listed_zero_without_a_tag_is_planned() {
    let suite = Suite::new("first-publish-listed-zero");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let report = report(&output);
    assert_eq!(report["packages"][0]["name"], "demo");
    assert_eq!(report["packages"][0]["note"], "already");
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// Without `--new`, a crate crates.io lacks fails the proof before the
/// draft: nothing is uploaded and GitHub takes no write.
#[tokio::test]
async fn without_new_a_missing_crate_still_fails_the_proof() {
    let suite = Suite::new("first-publish-without-new-fails");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    absent(&world, "demo-cli").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &[],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "the release proof failed, and nothing was published:\ndemo-cli: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-cli` at the default branch's tip"
      }
    }
    "#);
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "POST").await, 0);
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// `--new` without `VERCTL_REGISTRY_TOKEN` fails before any request,
/// naming the variable and the workflow secret, whether or not a trusted
/// token is set.
#[tokio::test]
async fn new_needs_the_registry_token() {
    let suite = Suite::new("first-publish-new-needs-token");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    absent(&world, "demo").await;
    let mut first_error = None;
    for envs in [
        &[][..],
        &[("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d")][..],
    ] {
        let output = release(&world, envs, &["--new"]);
        assert!(!output.status.success(), "{}", printed(&output));
        let text = raw_output(&output);
        match &first_error {
            None => first_error = Some(text),
            Some(expected) => assert_eq!(&text, expected),
        }
    }
    insta::assert_snapshot!(first_error.unwrap(), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "--new needs VERCTL_REGISTRY_TOKEN: set it locally to the crates.io token that creates new crates (run `verctl release bootstrap` locally; CI uses OIDC trusted publishing only)"
      }
    }
    "#);
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(received(&world.api).await, no_requests());
    assert_eq!(received(&world.github).await, no_requests());
}

/// With `--new`, the `trust` proof passes a crate crates.io lacks with a
/// notice to add its entry once the run creates it, where it fails a missing
/// crate as `Missing` otherwise. A plain `--new` adds no entry, so the notice
/// stays in the report as the prompt to run `release trust`, and the
/// `registry` notice, which the run resolved, does not.
#[tokio::test]
async fn new_run_passes_the_trust_proof_for_a_crate_it_creates() {
    let suite = Suite::new("first-publish-new-trust-proof");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--new"],
    );
    let report = report(&output);
    assert_eq!(
        proof_notices(&report, "registry", "demo"),
        Vec::<&Value>::new()
    );
    let notice = json!({
        "row": "notice",
        "check": "trust",
        "message": "demo: crates.io lacks it; add its entry with `verctl release trust demo` after this run creates it",
    });
    assert!(
        report["proof"].as_array().unwrap().contains(&notice),
        "{}",
        report["proof"]
    );
    assert_eq!(world.token_calls(), ["demo r3gistry"]);
}

/// `release --dry-run --new` plans what `release --new` plans: a
/// standalone `0.0.0` package crates.io lacks, read from the index, with its
/// tag. Without the flag the same dry run plans nothing.
/// It reads GitHub for the tag and the Release, and writes nothing there.
#[tokio::test]
async fn dry_run_new_plans_what_the_run_plans() {
    let suite = Suite::new("first-publish-dry-run-new-plans");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--dry-run", "--new"],
    );
    let planned = report(&output);
    assert_eq!(planned["outcome"], "released");
    assert_eq!(planned["packages"][0]["name"], "demo");
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    let notice = json!({
        "row": "notice",
        "check": "registry",
        "message": "demo: crates.io lacks it; this run creates it with the registry token",
    });
    assert!(
        planned["proof"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row == &notice),
        "{}",
        planned["proof"]
    );
    assert!(
        received(&world.index)
            .await
            .iter()
            .any(|(verb, route)| verb == "GET" && route == "/de/mo/demo")
    );
    let plain = report(&release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run"],
    ));
    assert_eq!(plain["outcome"], "nothing-to-release");
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_only_reads(&world.github).await;
}

/// Under `--dry-run`, `--new` needs no registry token: the dry run plans as
/// the real run would, and a notice names `VERCTL_REGISTRY_TOKEN` when it is
/// unset. Only a real run fails without it. Both need `GITHUB_TOKEN` to read
/// the tag and the Release.
#[tokio::test]
async fn dry_run_new_needs_no_registry_token() {
    let suite = Suite::new("first-publish-dry-run-new-no-token");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run", "--new"],
    );
    let planned = report(&output);
    assert_eq!(planned["packages"][0]["name"], "demo");
    let notices = planned["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{notices:?}");
    insta::assert_snapshot!(notices[0].as_str().unwrap(), @"a real run would fail: --new needs VERCTL_REGISTRY_TOKEN: set it locally to the crates.io token that creates new crates (run `verctl release bootstrap` locally; CI uses OIDC trusted publishing only)");
    let real = release(&world, &[], &["--new"]);
    assert!(!real.status.success(), "{}", printed(&real));
    insta::assert_snapshot!(raw_output(&real), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "--new needs VERCTL_REGISTRY_TOKEN: set it locally to the crates.io token that creates new crates (run `verctl release bootstrap` locally; CI uses OIDC trusted publishing only)"
      }
    }
    "#);
}

/// `release bootstrap` creates the missing member with the registry token and
/// adds its trusted publisher entry. An existing member (`demo-core`) that
/// already enforces `trustpub_only = true` is deferred to OIDC CI when no
/// `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set, leaving the draft Release open.
#[tokio::test]
async fn bootstrap_creates_a_crate_and_trusts_it() {
    let suite = Suite::new("first-publish-bootstrap-creates-trusts");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    accepts(&world.api, "demo-cli").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let report = report(&output);
    assert_eq!(report["outcome"], "deferred-to-oidc");
    assert_eq!(
        report["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(world.token_calls(), ["demo-cli r3gistry"]);
    let created = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "demo-cli")
        .unwrap();
    assert_eq!(created["note"], "created with the registry token");
    let deferred = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "demo-core")
        .unwrap();
    assert_eq!(deferred["note"], "deferred to OIDC (trustpub_only)");
    assert_eq!(
        proof_notices(&report, "registry", "demo-cli"),
        Vec::<&Value>::new()
    );
    assert_eq!(
        proof_notices(&report, "trust", "demo-cli"),
        Vec::<&Value>::new()
    );
    let notices: Vec<&str> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|notice| notice.as_str().unwrap())
        .collect();
    insta::assert_snapshot!(notices.join("\n"), @"left draft Release unpublished because demo-core enforce trustpub_only on crates.io and require OIDC trusted publishing; rerun the release workflow in CI to publish them and finalize the tag");
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// When `VERCTL_TRUSTED_PUBLISHING_TOKEN` is also set (CI `publish-new`),
/// `release bootstrap` publishes the existing `trustpub_only` member with the
/// OIDC token, creates and trusts the missing member with the registry token,
/// and finalizes the draft Release.
#[tokio::test]
async fn bootstrap_publishes_existing_trustpub_only_member_when_oidc_token_is_set() {
    let suite = Suite::new("first-publish-bootstrap-oidc-token");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    accepts(&world.api, "demo-cli").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = bootstrap(
        &world,
        &[
            BOTH[0],
            BOTH[1],
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &[],
    );
    let report = report(&output);
    assert_eq!(
        report["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(
        world.token_calls(),
        ["demo-cli r3gistry", "demo-core trust3d"]
    );
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// When an existing `trustpub_only` member (`demo-core`) is deferred during
/// local token-only bootstrap, any workspace crate depending on it (`demo-mid`,
/// even with `trustpub_only = false`) is deferred too, while an independent
/// missing crate (`demo-leaf`) is still created and trusted.
#[tokio::test]
async fn bootstrap_defers_transitive_workspace_dependents() {
    let suite = Suite::new("first-publish-bootstrap-transitive-defer");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-mid", "demo-leaf"]);
    let _ = common::write_config(
        world.root(),
        indoc! {"
            trusted_publishing_only: false
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    world.root().file(
        "demo-mid/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-mid"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { path = "../demo-core", version = "=0.7.0" }
        "#},
    );
    let head = world.commit("feat: link workspace dependency");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    known_on_crates_io(&world, "demo-mid", "0.7.0").await;
    allow_token_publishes(&world.api, "demo-mid").await;
    pending_on_crates_io(&world, "demo-leaf", "0.7.0").await;
    for name in ["demo-core", "demo-mid"] {
        entries(
            &world.api,
            name,
            vec![entry("acme", "demo", "release.yml", 1)],
        )
        .await;
    }
    entries(&world.api, "demo-leaf", Vec::new()).await;
    accepts(&world.api, "demo-leaf").await;
    new_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "deferred-to-oidc");
    assert_eq!(world.token_calls(), ["demo-leaf r3gistry"]);
    assert_eq!(
        parsed["trust"],
        json!([{ "name": "demo-leaf", "state": "added" }])
    );
    for name in ["demo-core", "demo-mid"] {
        let row = parsed["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|pkg| pkg["name"] == name)
            .unwrap();
        assert_eq!(row["note"], "deferred to OIDC (trustpub_only)", "{row}");
    }
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// Two crates named in one run are both created, and both get their entry.
#[tokio::test]
async fn bootstrap_creates_two_named_crates_in_one_run() {
    let suite = Suite::new("first-publish-bootstrap-two-named");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    for name in ["demo-core", "demo-cli"] {
        entries(&world.api, name, Vec::new()).await;
        accepts(&world.api, name).await;
    }
    new_release(&world, "v0.7.0", &head).await;
    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &["demo-core", "demo-cli"],
    );
    let report = report(&output);
    let mut trusted: Vec<String> = report["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(count(&world.api, "POST").await, 2);
}

/// Naming a crate allows only that crate: another one crates.io lacks fails
/// the proof as it does without `--new`, and nothing is uploaded.
#[tokio::test]
async fn bootstrap_creates_only_the_crates_it_names() {
    let suite = Suite::new("first-publish-bootstrap-only-named");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    absent(&world, "demo-core").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &["demo-cli"],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "the release proof failed, and nothing was published:\ndemo-core: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-core` at the default branch's tip\ndemo-core: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-core` at the default branch's tip"
      }
    }
    "#);
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "POST").await, 0);
}

/// A name no crate of the repository has fails before any request, listing
/// the crates it has.
#[tokio::test]
async fn bootstrap_refuses_an_unknown_name() {
    let suite = Suite::new("first-publish-bootstrap-unknown-name");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let output = bootstrap(&world, &BOTH, &["nosuch"]);
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "no crate named nosuch goes to crates.io from this repository; its crates are demo-core, demo-cli"
      }
    }
    "#);
    assert_eq!(received(&world.api).await, no_requests());
    assert_eq!(received(&world.github).await, no_requests());
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
}

/// A real `release bootstrap` checks both tokens before any write, and names
/// each missing one.
#[tokio::test]
async fn bootstrap_needs_both_tokens() {
    let suite = Suite::new("first-publish-bootstrap-needs-tokens");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    absent(&world, "demo").await;
    let mut outputs = Vec::new();
    for (label, envs) in [
        ("owner_only", &[BOTH[1]][..]),
        ("registry_only", &[BOTH[0]][..]),
        ("neither", &[][..]),
    ] {
        let output = bootstrap(&world, envs, &[]);
        assert!(!output.status.success(), "{}", printed(&output));
        outputs.push(format!("{label}: {}", raw_output(&output).trim()));
    }
    let _guard = SnapshotScope::new()
        .description("`release bootstrap` JSON errors for each missing-token combination")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(
        "first_publish_bootstrap_needs_both_tokens",
        outputs.join("\n")
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(received(&world.api).await, no_requests());
}

/// `release bootstrap --dry-run` needs neither crates.io token, only
/// `GITHUB_TOKEN` for its reads. It prints what both steps would do, the
/// release and the entry of each crate it would create, and writes nothing.
#[tokio::test]
async fn bootstrap_dry_run_needs_no_crates_io_token_and_lists_both_steps() {
    let suite = Suite::new("first-publish-bootstrap-dry-run");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = bootstrap(&world, &[("GITHUB_TOKEN", "gh-token")], &["--dry-run"]);
    let planned = report(&output);
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    assert_eq!(
        planned["trust"],
        json!([{ "name": "demo", "state": "would-add" }])
    );
    let notices = planned["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0]
            .as_str()
            .unwrap()
            .contains("VERCTL_REGISTRY_TOKEN")
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_only_reads(&world.github).await;
}

/// `--bootstrap` is no option of `release`.
#[tokio::test]
async fn the_bootstrap_flag_is_gone() {
    let suite = Suite::new("first-publish-bootstrap-flag-gone");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let output = release(&world, &[], &["--bootstrap"]);
    assert_eq!(output.status.code(), Some(2), "{}", printed(&output));
}

/// With `--stage-missing`, when only missing crates fail the release proof,
/// `release` opens the mutable draft Release at HEAD without publishing crates
/// or creating a tag.
/// It also clears `trust` missing-crate rows when `VERCTL_OWNER_TOKEN` runs
/// `trust`, accepts `VERCTL_NEW=false` beside `VERCTL_STAGE_MISSING=true` as
/// `release.yml` sets them, writes `staged=true` to `--github-output` and a
/// Markdown summary to `GITHUB_STEP_SUMMARY`, and exits zero with
/// `awaiting-bootstrap`.
#[tokio::test]
async fn stage_missing_opens_draft_and_writes_summary_without_publishing_or_tagging() {
    let suite = Suite::new("first-publish-stage-missing-draft");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.6.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    let uri = world.github.uri();
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&world.github)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(draft_release_json(&uri, "v0.7.0", &head)),
        )
        .expect(1)
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(draft_release_json(&uri, "v0.7.0", &head)),
        )
        .mount(&world.github)
        .await;

    let gh_output = world.tools.path().join("github-output");
    let gh_summary = world.tools.path().join("github-summary.md");
    let output = base(
        &world,
        &[
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
            ("VERCTL_NEW", "false"),
            ("VERCTL_STAGE_MISSING", "true"),
            ("GITHUB_STEP_SUMMARY", gh_summary.to_str().unwrap()),
        ],
    )
    .args(["--format", "json", "--color", "never", "release"])
    .args(["--crates-io-api", &world.api.uri()])
    .args(["--crates-io-index", &world.index.uri()])
    .args(["--github-output", gh_output.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(output.status.success(), "{}", printed(&output));
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "awaiting-bootstrap", "{parsed}");
    assert_eq!(parsed["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed["releases"],
        json!(["https://github.com/acme/demo/releases/tag/v0.7.0"]),
    );
    assert_eq!(world.token_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "PATCH").await, 0);
    assert_eq!(world.tools.read("github-output"), "staged=true\n");
    assert_eq!(
        world.tools.read("github-summary.md"),
        indoc! {"
            ### Release staged — awaiting first-publish bootstrap

            Mutable draft Release staged at HEAD with all built assets; no crates published and no tag created.

            - Draft Release: https://github.com/acme/demo/releases/tag/v0.7.0

            | Crate | Status |
            |:--|:--|
            | `demo-cli` | missing from crates.io |

            Run locally on the default branch to create the missing crates, register OIDC trusted publishing, and publish the staged draft:

            ```sh
            verctl release bootstrap
            ```
        "}
    );
}

/// Stateful GitHub Release mock for multi-pass bootstrap flows: tracks draft
/// creation (`POST /releases`) and publication (`PATCH /releases/1`), serving
/// the draft in `GET /releases` until published and serving the tag at `head`
/// once published.
async fn staged_release(world: &World<'_>, tag: &str, head: &str) {
    let uri = world.github.uri();
    let server = &world.github;
    let draft_created = Arc::new(AtomicBool::new(false));
    let published = Arc::new(AtomicBool::new(false));

    let tag_published = Arc::clone(&published);
    let tag_name = tag.to_owned();
    let tag_head = head.to_owned();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(move |_: &Request| {
            if tag_published.load(Ordering::SeqCst) {
                ResponseTemplate::new(200).set_body_json(json!({
                    "ref": format!("refs/tags/{tag_name}"),
                    "node_id": "R",
                    "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{tag_name}"),
                    "object": {
                        "type": "commit",
                        "sha": tag_head,
                        "url": format!("https://api.github.com/repos/acme/demo/git/commits/{tag_head}"),
                    },
                }))
            } else {
                gh_not_found()
            }
        })
        .mount(server)
        .await;

    let by_tag_published = Arc::clone(&published);
    let by_tag_uri = uri.clone();
    let by_tag_name = tag.to_owned();
    let by_tag_head = head.to_owned();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{tag}")))
        .respond_with(move |_: &Request| {
            if by_tag_published.load(Ordering::SeqCst) {
                ResponseTemplate::new(200).set_body_json(published_release_json(
                    &by_tag_uri,
                    &by_tag_name,
                    &by_tag_head,
                ))
            } else {
                gh_not_found()
            }
        })
        .mount(server)
        .await;

    let list_created = Arc::clone(&draft_created);
    let list_published = Arc::clone(&published);
    let list_uri = uri.clone();
    let list_tag = tag.to_owned();
    let list_head = head.to_owned();
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(move |_: &Request| {
            let body = if list_published.load(Ordering::SeqCst) {
                json!([published_release_json(&list_uri, &list_tag, &list_head)])
            } else if list_created.load(Ordering::SeqCst) {
                json!([draft_release_json(&list_uri, &list_tag, &list_head)])
            } else {
                json!([])
            };
            ResponseTemplate::new(200).set_body_json(body)
        })
        .mount(server)
        .await;

    let post_created = Arc::clone(&draft_created);
    let post_uri = uri.clone();
    let post_tag = tag.to_owned();
    let post_head = head.to_owned();
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(move |_: &Request| {
            post_created.store(true, Ordering::SeqCst);
            ResponseTemplate::new(201)
                .set_body_json(draft_release_json(&post_uri, &post_tag, &post_head))
        })
        .mount(server)
        .await;

    let get_published = Arc::clone(&published);
    let get_uri = uri.clone();
    let get_tag = tag.to_owned();
    let get_head = head.to_owned();
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(move |_: &Request| {
            let body = if get_published.load(Ordering::SeqCst) {
                published_release_json(&get_uri, &get_tag, &get_head)
            } else {
                draft_release_json(&get_uri, &get_tag, &get_head)
            };
            ResponseTemplate::new(200).set_body_json(body)
        })
        .mount(server)
        .await;

    let patch_published = Arc::clone(&published);
    let patch_tag = tag.to_owned();
    let patch_head = head.to_owned();
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(move |_: &Request| {
            patch_published.store(true, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_json(published_release_json(
                &uri,
                &patch_tag,
                &patch_head,
            ))
        })
        .mount(server)
        .await;
}

/// With `--stage-missing` and `VERCTL_TRUSTED_PUBLISHING_TOKEN`, CI publishes
/// an existing `trustpub_only` workspace prerequisite (`demo-core`) via OIDC
/// before returning `awaiting-bootstrap`, so a single local
/// `ver release bootstrap` can create and trust `demo-cli` and finalize the
/// staged draft Release without deadlocking.
#[tokio::test]
async fn stage_missing_publishes_existing_trustpub_prerequisite_then_bootstrap_finishes() {
    let suite = Suite::new("first-publish-stage-missing-oidc-prereq");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    world.root().file(
        "demo-cli/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-cli"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { path = "../demo-core", version = "=0.7.0" }
        "#},
    );
    let head = world.commit("feat: add demo-cli depending on demo-core");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    accepts(&world.api, "demo-cli").await;
    staged_release(&world, "v0.7.0", &head).await;

    let gh_output = world.tools.path().join("github-output");
    let gh_summary = world.tools.path().join("github-summary.md");
    let ci_output = base(
        &world,
        &[
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("VERCTL_STAGE_MISSING", "true"),
            ("GITHUB_STEP_SUMMARY", gh_summary.to_str().unwrap()),
        ],
    )
    .args(["--format", "json", "--color", "never", "release"])
    .args(["--crates-io-api", &world.api.uri()])
    .args(["--crates-io-index", &world.index.uri()])
    .args(["--github-output", gh_output.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(ci_output.status.success(), "{}", printed(&ci_output));
    let ci_report = report(&ci_output);
    assert_eq!(ci_report["outcome"], "awaiting-bootstrap", "{ci_report}");
    assert_eq!(ci_report["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        ci_report["packages"],
        json!([{ "name": "demo-core", "version": "0.7.0", "via": "cargo", "note": null }])
    );
    assert_eq!(world.token_calls(), ["demo-core trust3d"]);
    assert_eq!(count(&world.github, "POST").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 0);
    assert_eq!(world.tools.read("github-output"), "staged=true\n");
    assert_eq!(
        world.tools.read("github-summary.md"),
        indoc! {"
            ### Release staged — awaiting first-publish bootstrap

            Mutable draft Release staged at HEAD with all built assets and eligible existing crates published via OIDC; no tag created.

            - Draft Release: https://github.com/acme/demo/releases/tag/v0.7.0

            | Crate | Status |
            |:--|:--|
            | `demo-core` | published `0.7.0` via OIDC |
            | `demo-cli` | missing from crates.io |

            Run locally on the default branch to create the missing crates, register OIDC trusted publishing, and publish the staged draft:

            ```sh
            verctl release bootstrap
            ```
        "}
    );

    let local_output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let local_report = report(&local_output);
    assert_eq!(local_report["outcome"], "released", "{local_report}");
    assert_eq!(
        local_report["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(
        world.token_calls(),
        ["demo-cli r3gistry", "demo-core trust3d"]
    );
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "POST").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// In a 3-tier workspace (`demo-core` existing -> `demo-mid` missing ->
/// `demo-top` existing `trustpub_only`), CI `--stage-missing` publishes only
/// `demo-core`, local `bootstrap` creates and trusts `demo-mid` while
/// deferring `demo-top`, and a CI rerun publishes `demo-top` and finalizes the
/// tag.
#[tokio::test]
async fn stage_missing_skips_existing_dependents_of_missing_crate_in_three_tier_dag() {
    let suite = Suite::new("first-publish-stage-missing-three-tier-dag");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-mid", "demo-top"]);
    world.root().file(
        "demo-mid/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-mid"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { path = "../demo-core", version = "=0.7.0" }
        "#},
    );
    world.root().file(
        "demo-top/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-top"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-mid = { path = "../demo-mid", version = "=0.7.0" }
        "#},
    );
    let head = world.commit("feat: insert missing demo-mid between existing crates");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-mid", "0.7.0").await;
    known_on_crates_io(&world, "demo-top", "0.7.0").await;
    for name in ["demo-core", "demo-top"] {
        entries(
            &world.api,
            name,
            vec![entry("acme", "demo", "release.yml", 1)],
        )
        .await;
    }
    entries(&world.api, "demo-mid", Vec::new()).await;
    accepts(&world.api, "demo-mid").await;
    staged_release(&world, "v0.7.0", &head).await;

    let pass_one = release(
        &world,
        &[
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("VERCTL_STAGE_MISSING", "true"),
        ],
        &[],
    );
    let report_one = report(&pass_one);
    assert_eq!(report_one["outcome"], "awaiting-bootstrap", "{report_one}");
    assert_eq!(report_one["awaiting_bootstrap"], json!(["demo-mid"]));
    assert_eq!(world.token_calls(), ["demo-core trust3d"]);
    assert_eq!(count(&world.github, "PATCH").await, 0);

    let pass_two = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let report_two = report(&pass_two);
    assert_eq!(report_two["outcome"], "deferred-to-oidc", "{report_two}");
    assert_eq!(
        report_two["trust"],
        json!([{ "name": "demo-mid", "state": "added" }])
    );
    assert_eq!(
        world.token_calls(),
        ["demo-core trust3d", "demo-mid r3gistry"]
    );
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 0);

    Mock::given(method("GET"))
        .and(path("/crates/demo-mid"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .with_priority(5)
        .mount(&world.api)
        .await;

    let pass_three = release(
        &world,
        &[
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("VERCTL_STAGE_MISSING", "true"),
        ],
        &[],
    );
    let report_three = report(&pass_three);
    assert_eq!(report_three["outcome"], "released", "{report_three}");
    assert_eq!(
        world.token_calls(),
        ["demo-core trust3d", "demo-mid r3gistry", "demo-top trust3d"]
    );
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// Running local `release bootstrap` before CI publishes an existing
/// `trustpub_only` prerequisite defers both the existing crate and its new
/// dependent without attempting `release trust` on the unpublished new crate.
#[tokio::test]
async fn bootstrap_before_ci_defers_new_dependent_without_trusting_it() {
    let suite = Suite::new("first-publish-bootstrap-before-ci-defers-new");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    world.root().file(
        "demo-cli/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-cli"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { path = "../demo-core", version = "=0.7.0" }
        "#},
    );
    let head = world.commit("feat: add demo-cli depending on demo-core");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    staged_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "deferred-to-oidc", "{parsed}");
    assert_eq!(world.token_calls(), Vec::<String>::new());
    assert!(parsed.get("trust").is_none(), "{parsed}");
    for name in ["demo-core", "demo-cli"] {
        let row = parsed["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|pkg| pkg["name"] == name)
            .unwrap();
        assert_eq!(row["note"], "deferred to OIDC (trustpub_only)", "{row}");
    }
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 0);
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// `--stage-missing --dry-run` plans eligible OIDC prerequisite crates only
/// when `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set, omits missing crates, and
/// performs no writes.
#[tokio::test]
async fn stage_missing_dry_run_plans_eligible_oidc_prerequisites_only() {
    let suite = Suite::new("first-publish-stage-missing-dry-run");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    world.root().file(
        "demo-cli/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-cli"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { path = "../demo-core", version = "=0.7.0" }
        "#},
    );
    let head = world.commit("feat: add demo-cli depending on demo-core");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    staged_release(&world, "v0.7.0", &head).await;

    let without_oidc = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--stage-missing", "--dry-run"],
    );
    let parsed_without = report(&without_oidc);
    assert_eq!(parsed_without["outcome"], "awaiting-bootstrap");
    assert_eq!(parsed_without["packages"], json!([]));
    assert_eq!(parsed_without["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed_without["releases"],
        json!(["would create draft v0.7.0"])
    );

    let with_oidc = release(
        &world,
        &[
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
        ],
        &["--stage-missing", "--dry-run"],
    );
    let parsed_with = report(&with_oidc);
    assert_eq!(parsed_with["outcome"], "awaiting-bootstrap");
    assert_eq!(
        parsed_with["packages"],
        json!([{ "name": "demo-core", "version": "0.7.0", "via": "cargo", "note": null }])
    );
    assert_eq!(parsed_with["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed_with["releases"],
        json!(["would create draft v0.7.0"])
    );
    assert_only_reads(&world.github).await;
    assert_eq!(world.token_calls(), Vec::<String>::new());
}

/// `--new` and `--stage-missing` cannot both be enabled in one run.
#[tokio::test]
async fn stage_missing_and_new_cannot_be_combined() {
    let suite = Suite::new("first-publish-stage-missing-conflict");
    let world = World::new(&suite).await;
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let conflict = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--new", "--stage-missing"],
    );
    assert!(!conflict.status.success(), "{}", printed(&conflict));
    assert!(
        printed(&conflict).contains("--new and --stage-missing cannot be used together"),
        "{}",
        printed(&conflict)
    );
}

/// `--stage-missing` still fails hard without creating a draft when any proof
/// fails for a reason other than a crate missing from crates.io (such as an
/// existing crate lacking a declared owner).
#[tokio::test]
async fn stage_missing_still_fails_when_an_owner_proof_fails() {
    let suite = Suite::new("first-publish-stage-missing-owner-fails");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let _ = common::write_config(
        world.root(),
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let head = world.commit("chore: declare owners");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    Mock::given(method("GET"))
        .and(path("/crates/demo-core/owners"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "users": [{
                "id": 1,
                "login": "someone-else",
                "kind": "user",
                "url": "https://github.com/someone-else",
                "name": null,
            }]
        })))
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .mount(&world.api)
        .await;
    world.mark_live("demo-core");
    index_after_publish(&world, "demo-core", "0.6.0").await;
    newest_version(&world, "demo-core", "0.6.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&world.github)
        .await;

    let output = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--stage-missing"],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    assert!(
        printed(&output).contains("lacks owner any-victor"),
        "{}",
        printed(&output)
    );
    assert_eq!(
        count(&world.github, "POST").await,
        0,
        "no draft should open"
    );
}

/// Options written before the verb reach `release bootstrap`: the crates.io
/// API and index named after `release` are the ones the run reads, and not
/// the production defaults the verb's own options use.
#[tokio::test]
async fn bootstrap_uses_the_options_written_before_the_verb() {
    let suite = Suite::new("first-publish-bootstrap-options-before");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = base(&world, &[("GITHUB_TOKEN", "gh-token")])
        .args(["--format", "json", "--color", "never", "release"])
        .args(["--crates-io-api", &world.api.uri()])
        .args(["--crates-io-index", &world.index.uri()])
        .args(["bootstrap", "--dry-run"])
        .output()
        .unwrap();
    let planned = report(&output);
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    assert_eq!(
        planned["trust"],
        json!([{ "name": "demo", "state": "would-add" }])
    );
    assert!(
        received(&world.api)
            .await
            .iter()
            .any(|(verb, route)| verb == "GET" && route == "/crates/demo/owners")
    );
    assert!(
        received(&world.index)
            .await
            .iter()
            .any(|(verb, route)| verb == "GET" && route == "/de/mo/demo")
    );
}

/// A crate the run may create whose upload finds the index already listing it,
/// while crates.io's owners still answer 404, is reported as already
/// published, and still gets its trusted publisher entry.
#[tokio::test]
async fn bootstrap_trusts_a_crate_the_index_already_lists() {
    let suite = Suite::new("first-publish-bootstrap-index-lists");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    world.mark_live("demo-core");
    index_after_publish(&world, "demo-core", "0.7.0").await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core/owners"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(3)
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core/owners"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "users": [{
                "id": 1,
                "login": "any-victor",
                "kind": "user",
                "url": "https://github.com/any-victor",
                "name": null,
            }]
        })))
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "crate": { "trustpub_only": false } })),
        )
        .mount(&world.api)
        .await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    for name in ["demo-core", "demo-cli"] {
        entries(&world.api, name, Vec::new()).await;
        accepts(&world.api, name).await;
    }
    new_release(&world, "v0.7.0", &head).await;
    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let report = report(&output);
    let mut trusted: Vec<String> = report["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(world.token_calls(), ["demo-cli r3gistry"]);
    assert_eq!(count(&world.api, "POST").await, 2);
}

/// `release bootstrap` accepts global options written before the `release`
/// verb when invoked directly via `ver`.
#[tokio::test]
async fn bootstrap_runs_directly_via_ver_with_options_before_the_verb() {
    let suite = Suite::new("first-publish-bootstrap-direct-ver");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let bin = world.tools.dir("served-bin");
    symlink(env!("CARGO_BIN_EXE_ver"), bin.join("ver")).unwrap();
    let mut command = Command::new(bin.join("ver"));
    for (key, _) in env::vars_os() {
        if common::is_cleared(&key)
            || key
                .to_str()
                .is_some_and(|key| key == "CI" || key.starts_with("GITHUB_"))
        {
            command.env_remove(key);
        }
    }
    command
        .current_dir(world.repo())
        .env(
            "PATH",
            format!("{}:{}", bin.display(), env::var("PATH").unwrap_or_default()),
        )
        .env("GITHUB_API_URL", world.github.uri())
        .env("GITHUB_TOKEN", "gh-token")
        .env("COLUMNS", "400");
    let output = command
        .args(["--format", "json", "--color", "never", "release"])
        .args(["--crates-io-api", &world.api.uri()])
        .args(["--crates-io-index", &world.index.uri()])
        .args(["bootstrap", "--dry-run"])
        .output()
        .unwrap();
    let planned = report(&output);
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    assert!(
        received(&world.api)
            .await
            .contains(&("GET".to_owned(), "/crates/demo/owners".to_owned()))
    );
}

/// `PUT /crates/new` responder that returns `429` with a real `Retry-After`
/// header once for `rate_limited_crate`, then accepts all uploads normally.
struct RateLimitOnce {
    tools: PathBuf,
    target: &'static str,
    retry_after: &'static str,
    failed: AtomicBool,
}

impl Respond for RateLimitOnce {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let name = uploaded_crate_name(&request.body);
        if name == self.target && !self.failed.swap(true, Ordering::SeqCst) {
            return ResponseTemplate::new(429)
                .insert_header("Retry-After", self.retry_after)
                .set_body_json(json!({
                    "errors": [{
                        "detail": "You have published too many new crates in a short period of time."
                    }]
                }));
        }
        PublishResponder {
            tools: self.tools.clone(),
        }
        .record_and_accept(request)
    }
}

/// `PUT /crates/new` responder that returns a fatal HTTP `500` for `target`
/// while accepting every earlier crate.
struct FailCrate {
    tools: PathBuf,
    target: &'static str,
}

impl Respond for FailCrate {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let name = uploaded_crate_name(&request.body);
        if name == self.target {
            return ResponseTemplate::new(500).set_body_json(json!({
                "errors": [{ "detail": "unexpected registry failure" }]
            }));
        }
        PublishResponder {
            tools: self.tools.clone(),
        }
        .record_and_accept(request)
    }
}

/// When `release bootstrap` hits a real HTTP `429 Too Many Requests` with a
/// `Retry-After` header after creating `demo-core`, it trusts `demo-core`,
/// retries `PUT /crates/new` for `demo-cli` without re-packaging, registers
/// `demo-cli`, and publishes the draft Release into its tag.
#[tokio::test]
async fn bootstrap_trusts_created_batch_and_resumes_after_rate_limit() {
    let suite = Suite::new("first-publish-bootstrap-rate-limit-resume");
    let world = World::new(&suite).await;
    world.fake_cargo();
    Mock::given(method("PUT"))
        .and(path("/crates/new"))
        .respond_with(RateLimitOnce {
            tools: world.tools.path().to_path_buf(),
            target: "demo-cli",
            retry_after: "Sat, 19 Oct 2024 01:23:45 GMT",
            failed: AtomicBool::new(false),
        })
        .with_priority(1)
        .mount(&world.api)
        .await;
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    for name in ["demo-core", "demo-cli"] {
        entries(&world.api, name, Vec::new()).await;
        accepts(&world.api, name).await;
    }
    new_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let parsed = report(&output);
    let mut trusted: Vec<String> = parsed["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(
        world.cargo_calls().len(),
        2,
        "429 retry must reuse the packaged .crate without re-running cargo package: {:?}",
        world.cargo_calls()
    );
    assert_eq!(count(&world.api, "PUT").await, 3);
    assert_eq!(count(&world.api, "POST").await, 2);
    assert_eq!(count(&world.github, "PATCH").await, 1);
    let verctl_lines: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("verctl:"))
        .collect();
    insta::assert_snapshot!(verctl_lines.join("\n"), @"verctl: demo-cli@0.7.0 hit crates.io rate limit (try again after Sat, 19 Oct 2024 01:23:45 GMT); registered trusted publishing for 1 crate(s), waiting 0s before retrying");
}

/// When a later upload fails fatally during `release bootstrap`, crates already
/// created earlier in the same run still receive their trusted publisher entry
/// before the command exits non-zero.
#[tokio::test]
async fn bootstrap_trusts_created_crates_even_when_a_later_upload_fails() {
    let suite = Suite::new("first-publish-bootstrap-partial-failure");
    let world = World::new(&suite).await;
    world.fake_cargo();
    Mock::given(method("PUT"))
        .and(path("/crates/new"))
        .respond_with(FailCrate {
            tools: world.tools.path().to_path_buf(),
            target: "demo-cli",
        })
        .with_priority(1)
        .mount(&world.api)
        .await;
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(&world.api, "demo-core", Vec::new()).await;
    accepts(&world.api, "demo-core").await;
    new_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    assert_eq!(
        count(&world.api, "POST").await,
        1,
        "demo-core must still be trusted before exiting on demo-cli failure"
    );
    assert_eq!(count(&world.api, "PATCH").await, 1);
}

/// When a crate already has this repository's trusted publisher entry but
/// `trustpub_only` is still false, `release trust --dry-run` reports
/// `would-enforce` without writing, and `release trust` sends only
/// `PATCH /crates/{name}` (0 `POST`) and reports `enforced`.
#[tokio::test]
async fn trust_enforces_trustpub_only_when_entry_already_exists() {
    let suite = Suite::new("first-publish-trust-enforces-existing");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    allow_token_publishes(&world.api, "demo").await;
    entries(
        &world.api,
        "demo",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    accepts_trustpub_only(&world.api, "demo").await;

    let preview = trust(
        &world,
        &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)],
        &["--dry-run"],
    );
    assert_eq!(
        rows(&preview),
        [json!({ "name": "demo", "state": "would-enforce" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 0);

    let applied = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(
        rows(&applied),
        [json!({ "name": "demo", "state": "enforced" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 1);
}

/// When a crate lacks both the entry and `trustpub_only`, `release trust`
/// creates the GitHub trusted publisher config (`POST`) strictly before
/// enabling `trustpub_only` (`PATCH`), so a failed `POST` never locks the
/// crate out.
#[tokio::test]
async fn trust_adds_entry_before_enforcing_trustpub_only() {
    let suite = Suite::new("first-publish-trust-post-before-patch");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    allow_token_publishes(&world.api, "demo").await;
    entries(&world.api, "demo", Vec::new()).await;
    accepts(&world.api, "demo").await;

    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(rows(&output), [json!({ "name": "demo", "state": "added" })]);
    let writes: Vec<(String, String)> = received(&world.api)
        .await
        .into_iter()
        .filter(|(method, _)| method == "POST" || method == "PATCH")
        .collect();
    assert_eq!(
        writes,
        [
            (
                "POST".to_owned(),
                "/trusted_publishing/github_configs".to_owned(),
            ),
            ("PATCH".to_owned(), "/crates/demo".to_owned()),
        ]
    );
}

/// `--allow-token-publish`, `VERCTL_ALLOW_TOKEN_PUBLISH=true`, and
/// `trusted_publishing_only: false` in `.ctl/ver.yaml` all leave
/// `trustpub_only` unchanged.
#[tokio::test]
async fn trust_opt_outs_skip_enforcing_trustpub_only() {
    let suite = Suite::new("first-publish-trust-opt-outs");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    allow_token_publishes(&world.api, "demo").await;
    entries(
        &world.api,
        "demo",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;

    let by_flag = trust(
        &world,
        &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)],
        &["--allow-token-publish"],
    );
    assert_eq!(
        rows(&by_flag),
        [json!({ "name": "demo", "state": "already-set" })]
    );

    let by_env = trust(
        &world,
        &[
            ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
            ("VERCTL_ALLOW_TOKEN_PUBLISH", "true"),
        ],
        &[],
    );
    assert_eq!(
        rows(&by_env),
        [json!({ "name": "demo", "state": "already-set" })]
    );

    let _ = common::write_config(
        world.root(),
        indoc! {"
            trusted_publishing_only: false
            packages:
              - name: demo
                path: demo/Cargo.toml
        "},
    );
    let by_config = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(
        rows(&by_config),
        [json!({ "name": "demo", "state": "already-set" })]
    );
    assert_eq!(count(&world.api, "PATCH").await, 0);
}

/// Adding a new workspace member (`demo-cli`) alongside an already-live member
/// (`demo-core`) that enforces `trustpub_only = true`: `release bootstrap`
/// publishes and patches only `demo-cli`, never uploading or patching
/// `demo-core`. With `--allow-token-publish`, it skips the `PATCH`.
#[tokio::test]
async fn bootstrap_only_touches_newly_created_member_and_respects_allow_token_publish() {
    let suite = Suite::new("first-publish-bootstrap-only-new-member");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    accepts(&world.api, "demo-cli").await;
    new_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &["--allow-token-publish"],
    );
    let parsed = report(&output);
    assert_eq!(
        parsed["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(world.token_calls(), ["demo-cli r3gistry"]);
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 0);
    let notices = parsed["notices"].as_array().unwrap();
    assert!(
        notices.iter().any(|notice| notice
            .as_str()
            .is_some_and(|text| text.contains("demo-cli: --allow-token-publish skipped"))),
        "{notices:?}"
    );
}

/// A virtual workspace at `0.0.0` with no CHANGELOG, committed as the tip of
/// `main`. `extra_config` appends top-level sections such as `assets:`.
fn zero_workspace(root: &Root<'_>, members: &[&str], extra_config: &str) {
    let _ = common::write_config(
        root,
        &formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
            {extra_config}"},
    );
    let listed = members
        .iter()
        .map(|name| format!(r#""{name}""#))
        .collect::<Vec<_>>()
        .join(", ");
    root.file(
        "Cargo.toml",
        formatdoc! {r#"
            [workspace]
            resolver = "3"
            members = [{listed}]

            [workspace.package]
            version = "0.0.0"
            edition = "2024"
        "#},
    );
    for name in members {
        root.file(format!("{name}/src/lib.rs"), "");
        root.file(
            format!("{name}/Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version.workspace = true
                edition.workspace = true
            "#},
        );
    }
    common::on_default_branch(root);
}

/// A Cargo workspace at `0.0.0` whose members are absent from crates.io joins
/// `release bootstrap`, creates and trusts every member, and publishes
/// `v0.0.0` without requiring declared binary assets.
#[tokio::test]
async fn bootstrap_creates_a_zero_workspace_and_trusts_every_member() {
    let suite = Suite::new("first-publish-bootstrap-zero-workspace");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(
        world.root(),
        &["demo-core", "demo-cli"],
        indoc! {"
            assets:
              darwin-arm64: {}
              linux-x64: {}
        "},
    );
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.0.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.0.0").await;
    for name in ["demo-core", "demo-cli"] {
        entries(&world.api, name, Vec::new()).await;
        accepts(&world.api, name).await;
    }
    new_release(&world, "v0.0.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "released", "{parsed}");
    let mut trusted: Vec<String> = parsed["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(count(&world.api, "POST").await, 2);
    assert_eq!(count(&world.api, "PATCH").await, 2);
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(draft["draft"], true, "{draft}");
    let published = body_of(&world.github, "PATCH", "/repos/acme/demo/releases/1").await;
    assert_eq!(published["tag_name"], "v0.0.0", "{published}");
    assert_eq!(published["draft"], false, "{published}");
}

/// Without `--new`, an unbootstrapped `0.0.0` Cargo workspace stays out of
/// `release`; under `release bootstrap --dry-run` it plans `v0.0.0` and lists
/// every crate it would create and trust.
#[tokio::test]
async fn unbootstrapped_zero_workspace_stays_out_without_new() {
    let suite = Suite::new("first-publish-unbootstrapped-zero-ws");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(world.root(), &["demo-core", "demo-cli"], "");
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.0.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;

    let plain = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let plain_report = report(&plain);
    assert_eq!(
        plain_report["outcome"], "nothing-to-release",
        "{plain_report}"
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "POST").await, 0);

    let dry = bootstrap(&world, &[("GITHUB_TOKEN", "gh-token")], &["--dry-run"]);
    let dry_report = report(&dry);
    assert_eq!(dry_report["releases"], json!(["would create v0.0.0"]));
    let mut would_trust: Vec<String> = dry_report["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    would_trust.sort();
    assert_eq!(
        would_trust,
        [r#""demo-cli" "would-add""#, r#""demo-core" "would-add""#]
    );
}

/// A `0.0.0` Cargo workspace whose members are already listed on crates.io
/// without tag `v0.0.0` joins plain `release` and publishes `v0.0.0` without
/// re-uploading any crate.
#[tokio::test]
async fn a_listed_zero_workspace_without_a_tag_is_planned() {
    let suite = Suite::new("first-publish-listed-zero-ws");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(world.root(), &["demo-core", "demo-cli"], "");
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.0.0").await;
    live_on_crates_io(&world, "demo-cli", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;

    let output = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "released", "{parsed}");
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// A `0.0.0` Cargo workspace where one member is already listed at `0.0.0` and
/// another is still missing stays out of plain `release` and out of
/// `bootstrap` naming only the listed member, and joins once `--new` allows
/// the missing member.
#[tokio::test]
async fn partially_listed_zero_workspace_requires_new_for_missing_members() {
    let suite = Suite::new("first-publish-partial-zero-ws");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(world.root(), &["demo-core", "demo-cli"], "");
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.0.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;

    let plain = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let plain_report = report(&plain);
    assert_eq!(
        plain_report["outcome"], "nothing-to-release",
        "{plain_report}"
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());

    let partial = bootstrap(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run", "demo-core"],
    );
    let partial_report = report(&partial);
    assert_eq!(
        partial_report["outcome"], "nothing-to-release",
        "{partial_report}"
    );

    let resume = bootstrap(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run", "demo-cli"],
    );
    let resume_report = report(&resume);
    assert_eq!(resume_report["releases"], json!(["would create v0.0.0"]));
}

/// Plain `verctl release` in CI refuses `VERCTL_REGISTRY_TOKEN` when the
/// configuration uploads to crates.io (even with
/// `--allow-static-registry-token`), before making any GitHub, crates.io, or
/// cargo call.
#[tokio::test]
async fn ci_refuses_static_registry_token_for_crates_io_before_upload() {
    let suite = Suite::new("first-publish-ci-refuses-static-token");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.1.0")]);
    let mut first_error = None;
    for ci_env in [("CI", "true"), ("GITHUB_ACTIONS", "true")] {
        for extra in [&[][..], &["--allow-static-registry-token"][..]] {
            let output = release(
                &world,
                &[
                    ci_env,
                    ("GITHUB_TOKEN", "gh-token"),
                    ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
                ],
                extra,
            );
            assert!(!output.status.success(), "{}", printed(&output));
            let text = raw_output(&output);
            match &first_error {
                None => first_error = Some(text),
                Some(expected) => assert_eq!(&text, expected),
            }
        }
    }
    insta::assert_snapshot!(first_error.unwrap(), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "VERCTL_REGISTRY_TOKEN is not allowed for crates.io uploads in CI: publish crates.io packages from CI with OIDC trusted publishing (VERCTL_TRUSTED_PUBLISHING_TOKEN) and run `verctl release bootstrap` locally for new crates"
      }
    }
    "#);
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(received(&world.api).await, no_requests());
    assert_eq!(received(&world.github).await, no_requests());
}

/// `verctl release --new` and `verctl release bootstrap` refuse to run in CI
/// (with or without `--dry-run` or tokens) before making any network or cargo
/// call.
#[tokio::test]
async fn ci_refuses_new_and_bootstrap_before_upload() {
    let suite = Suite::new("first-publish-ci-refuses-new-bootstrap");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let mut new_error = None;
    let mut bootstrap_error = None;
    for ci_env in [("CI", "true"), ("GITHUB_ACTIONS", "true")] {
        for args in [&["--new"][..], &["--new", "--dry-run"][..]] {
            let output = release(
                &world,
                &[
                    ci_env,
                    ("GITHUB_TOKEN", "gh-token"),
                    ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
                ],
                args,
            );
            assert!(!output.status.success(), "{}", printed(&output));
            let text = raw_output(&output);
            match &new_error {
                None => new_error = Some(text),
                Some(expected) => assert_eq!(&text, expected),
            }
        }
        for args in [&[][..], &["--dry-run"][..]] {
            let output = bootstrap(
                &world,
                &[
                    ci_env,
                    ("GITHUB_TOKEN", "gh-token"),
                    ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
                    ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
                ],
                args,
            );
            assert!(!output.status.success(), "{}", printed(&output));
            let text = raw_output(&output);
            match &bootstrap_error {
                None => bootstrap_error = Some(text),
                Some(expected) => assert_eq!(&text, expected),
            }
        }
    }
    insta::assert_snapshot!(new_error.unwrap(), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "creating new crates on crates.io (`--new` / `bootstrap`) is not allowed in CI: run `verctl release bootstrap` locally and let CI publish existing crates through OIDC trusted publishing"
      }
    }
    "#);
    insta::assert_snapshot!(bootstrap_error.unwrap(), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "creating new crates on crates.io (`--new` / `bootstrap`) is not allowed in CI: run `verctl release bootstrap` locally and let CI publish existing crates through OIDC trusted publishing"
      }
    }
    "#);
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(received(&world.api).await, no_requests());
    assert_eq!(received(&world.github).await, no_requests());
}

/// Non-crates.io repositories (such as custom registries with `query:`) may
/// still pass `VERCTL_REGISTRY_TOKEN` in CI when explicitly opted in.
#[tokio::test]
async fn ci_allows_static_registry_token_for_non_crates_io_registry() {
    let suite = Suite::new("first-publish-ci-allows-custom-token");
    let world = World::new(&suite).await;
    let _ = common::write_config(
        world.root(),
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
                query: ["sh", "-c", 'test "$REGISTRY_TOKEN" = t0ken && echo 0.1.0']
        "#},
    );
    world.root().file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#},
    );
    world.root().file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.1.0

            - First.
        "},
    );
    common::on_default_branch(world.root());
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.1.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/tags/v0.1.0",
            "node_id": "R",
            "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v0.1.0",
            "object": {
                "type": "commit",
                "sha": head,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{head}")
            }
        })))
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.1.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "html_url": "https://github.com/acme/demo/releases/tag/v0.1.0",
            "tag_name": "v0.1.0",
            "draft": false,
            "assets": []
        })))
        .mount(&world.github)
        .await;

    let refused = release(
        &world,
        &[
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_REGISTRY_TOKEN", "t0ken"),
        ],
        &["--registry-token-env", "REGISTRY_TOKEN"],
    );
    assert!(!refused.status.success(), "{}", printed(&refused));
    insta::assert_snapshot!(raw_output(&refused), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "VERCTL_REGISTRY_TOKEN in CI requires explicit opt-in (--allow-static-registry-token or VERCTL_ALLOW_STATIC_REGISTRY_TOKEN=true) for non-crates.io registries without OIDC trusted publishing"
      }
    }
    "#);

    let output = release(
        &world,
        &[
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_REGISTRY_TOKEN", "t0ken"),
            ("VERCTL_ALLOW_STATIC_REGISTRY_TOKEN", "true"),
        ],
        &["--registry-token-env", "REGISTRY_TOKEN"],
    );
    assert!(output.status.success(), "{}", printed(&output));
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "nothing-to-release", "{parsed}");
}
