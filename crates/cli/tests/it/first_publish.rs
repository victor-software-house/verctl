//! `release bootstrap` and `release trust` through the binary, against a
//! recorded crates.io, a stand-in `cargo`, and a recorded GitHub.

mod bootstrap;
mod new_crates;
mod stage_missing;
mod trust;
mod zero_and_ci;

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::common;
use crate::common::{Root, SnapshotScope, Suite, TestRepo, off_actions, printed, raw_output};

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
        let script = verctl_test_support::fixture!("first_publish/fake-cargo.sh")
            .text()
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
