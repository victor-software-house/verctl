//! `release` drafts a Release with no tag, uploads its assets, publishes to
//! the registries, then publishes the draft, which creates the tag. `status`
//! and `release` see each state through the binary.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::{env, fs};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use indoc::{formatdoc, indoc};
use verctl::pending::Assets;
use wiremock::matchers::{header, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{self, Root, Suite, TestRepo};

const CONFIG: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
        publisher: none
    assets:
      linux-x64: {}
"};

fn manifest(version: &str) -> String {
    formatdoc! {r#"
        [package]
        name = "demo"
        version = "{version}"
    "#}
}

/// A repository whose first commit sets `demo` to 1.0.0 and whose second sets
/// 1.1.0, with `origin/main` at the second. Returns the repo and both commits.
fn two_versions<'suite>(suite: &'suite Suite, name: &str) -> (TestRepo<'suite>, String, String) {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(repo.root(), CONFIG);
    repo.file("Cargo.toml", manifest("1.0.0")).file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First.
        "},
    );
    let first = repo.commit("demo 1.0.0");
    repo.file("Cargo.toml", manifest("1.1.0")).file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.1.0

            - Second.

            ## demo 1.0.0

            - First.
        "},
    );
    let second = repo.commit("demo 1.1.0");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &second]);
    (repo, first, second)
}

fn draft_release_json(tag: &str, assets: &[&str]) -> serde_json::Value {
    release_json(tag, &serde_json::json!(true), assets)
}

fn published_release_json(tag: &str, assets: &[&str]) -> serde_json::Value {
    release_json(tag, &serde_json::json!(false), assets)
}

fn release_json(tag: &str, draft: &serde_json::Value, assets: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "id": 1,
        "html_url": format!("https://github.com/acme/demo/releases/tag/{tag}"),
        "tag_name": tag,
        "draft": draft,
        "immutable": false,
        "assets": assets
            .iter()
            .map(|name| serde_json::json!({ "name": name, "state": "uploaded" }))
            .collect::<Vec<_>>()
    })
}

async fn tag_at(server: &MockServer, tag: &str, sha: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": format!("refs/tags/{tag}"),
            "node_id": "R",
            "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{tag}"),
            "object": {
                "type": "commit",
                "sha": sha,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{sha}")
            }
        })))
        .mount(server)
        .await;
}

/// GitHub as the two versions leave it: 1.1.0 published with its tarball, and
/// 1.0.0 a draft with none, which only the list shows.
async fn github_with_an_old_draft(first: &str, second: &str) -> MockServer {
    let server = MockServer::start().await;
    tag_at(&server, "v1.1.0", second).await;
    tag_at(&server, "v1.0.0", first).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v1.1.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_release_json(
                "v1.1.0",
                &["demo_1.1.0_linux_x64.tar.gz"],
            )),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v1.0.0"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            published_release_json("v1.1.0", &["demo_1.1.0_linux_x64.tar.gz"]),
            draft_release_json("v1.0.0", &[])
        ])))
        .mount(&server)
        .await;
    server
}

/// verctl with no host `CI` or `GITHUB_*` variable, so each run sees only
/// the GitHub the test sets. On a pull request CI sets `GITHUB_BASE_REF`,
/// and the release proof would then fetch that branch from the fixture's
/// fake origin.
fn off_actions() -> Command {
    let mut command = common::verctl();
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|key| key == "CI" || key.starts_with("GITHUB_"))
        {
            command.env_remove(key);
        }
    }
    command
}

fn run(root: &Path, server: &MockServer, args: &[&str]) -> Output {
    off_actions()
        .current_dir(root)
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", server.uri())
        .args(args)
        .output()
        .unwrap()
}

/// GitHub as HEAD's version leaves it: 1.1.0 a draft with no tarball, which
/// only the list shows. The tag exists.
async fn github_with_a_draft_at_head(second: &str) -> MockServer {
    let server = MockServer::start().await;
    tag_at(&server, "v1.1.0", second).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v1.1.0"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!([draft_release_json("v1.1.0", &[])])),
        )
        .mount(&server)
        .await;
    server
}

fn plan(root: &Root<'_>, server: &MockServer) -> String {
    let out = root.path().join("github-output");
    let output = run(
        root.path(),
        server,
        &["status", "--github-output", out.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    root.read("github-output")
}

/// A draft at a version HEAD does not contain stays unreleased.
/// HEAD's own Release is complete, so the plan is empty and names nothing of
/// the older commit.
#[tokio::test]
async fn a_draft_at_a_version_head_no_longer_holds_is_not_planned() {
    let suite = Suite::new("drafts-old-not-planned");
    let (repo, first, second) = two_versions(&suite, "old");
    let server = github_with_an_old_draft(&first, &second).await;
    let written = plan(repo.root(), &server).replace(env!("CARGO_PKG_VERSION"), "<version>");
    insta::assert_snapshot!("drafts_older_version_not_planned", written);
}

/// A draft at HEAD's version is planned at HEAD: the plan lists HEAD, the
/// asset job the draft lacks, and the assets it expects as comma-separated
/// file names.
#[tokio::test]
async fn a_draft_at_head_is_planned_at_head_with_its_assets() {
    let suite = Suite::new("drafts-head-planned");
    let (repo, _, second) = two_versions(&suite, "head");
    let server = github_with_a_draft_at_head(&second).await;
    let written = plan(repo.root(), &server)
        .replace(&second, "<head>")
        .replace(env!("CARGO_PKG_VERSION"), "<version>");
    insta::assert_snapshot!("drafts_draft_at_head_planned", written);
}

/// `release` at a commit whose Release is finished does nothing, even though
/// an older version's draft is still open. A finalize leg runs there after
/// another leg finished its Release.
#[tokio::test]
async fn release_at_a_finished_commit_reports_nothing_to_release() {
    let suite = Suite::new("drafts-finished-commit");
    let (repo, first, second) = two_versions(&suite, "finished");
    let server = github_with_an_old_draft(&first, &second).await;
    let output = run(repo.path(), &server, &["release", "--color", "never"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nothing to release"), "{stdout}");
}

/// `--releases-only` starts no publisher, so a package the registry does not
/// list stops the run before any upload.
#[tokio::test]
async fn releases_only_refuses_a_package_the_registry_lacks() {
    let suite = Suite::new("drafts-releases-only-refuses");
    let root = suite.scenario("refuses");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
                query: ["true"]
        "#},
    );
    root.file("Cargo.toml", manifest("0.0.1"));
    root.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.0.1

            - First.
        "},
    );
    common::on_default_branch(&root);
    let server = MockServer::start().await;
    for missing in [
        "/repos/acme/demo/git/ref/tags/v0.0.1",
        "/repos/acme/demo/releases/tags/v0.0.1",
    ] {
        Mock::given(method("GET"))
            .and(path(missing))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "message": "Not Found",
                "documentation_url": "https://docs.github.com"
            })))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let output = run(
        root.path(),
        &server,
        &["release", "--releases-only", "--color", "never"],
    );
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let said = format!("{stderr}{stdout}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        said.contains("--releases-only starts no publisher"),
        "{said}"
    );
}

/// How a test package's upload behaves.
#[derive(Clone, Copy)]
enum Upload {
    /// The registry lists the version from the start, so no upload runs.
    Listed,
    /// The upload reaches the mock, and the registry lists the version after.
    Succeeds,
    /// The upload reaches the mock, then fails with crates.io's 429.
    RateLimited,
}

/// What crates.io prints when it refuses an upload for its rate limit.
const RATE_LIMITED: &str = "the remote server responded with an error (status 429 Too Many Requests): Please try again after Fri, 13 Nov 2026 19:00:00 GMT or email help@crates.io";

/// The tag every crate of the order tests shares.
const TAG: &str = "v0.4.0";

/// The tarball the order tests declare.
const TARBALL: &str = "core_0.4.0_linux_x64.tar.gz";

/// Write `body` as the shell script `name` in `root`, and return the argv
/// that runs it through `sh`, so a test never executes a file it wrote a moment
/// before.
fn script(root: &Root<'_>, name: &str, body: &str) -> String {
    let path = root.file(name, body);
    format!(r#"["sh", "{}"]"#, path.display())
}

/// One package of [`crates`]: its manifest and changelog at `0.4.0`, and its
/// entry under `packages`, whose upload `curl -fsS <uri>/__upload/{name}` the
/// mock records and whose `query` lists the version once that upload ran.
fn crate_entry(root: &Root<'_>, uri: &str, name: &str, upload: Upload) -> String {
    let marker = root.path().join(format!("{name}.up"));
    let marker = marker.display();
    let upload_body = match upload {
        Upload::Listed | Upload::Succeeds => formatdoc! {r#"
            curl -fsS "{uri}/__upload/{name}" > /dev/null
            touch "{marker}"
        "#},
        Upload::RateLimited => formatdoc! {r#"
            curl -fsS "{uri}/__upload/{name}" > /dev/null
            echo "{RATE_LIMITED}" >&2
            exit 101
        "#},
    };
    let query_body = match upload {
        Upload::Listed => "echo 0.4.0\n".to_owned(),
        Upload::Succeeds | Upload::RateLimited => formatdoc! {r#"
            test -f "{marker}" && echo 0.4.0
        "#},
    };
    root.file(
        format!("{name}/Cargo.toml"),
        formatdoc! {r#"
            [package]
            name = "{name}"
            version = "0.4.0"
        "#},
    );
    root.file(
        format!("{name}/CHANGELOG.md"),
        formatdoc! {"
            # Changelog

            ## {name} 0.4.0

            - First.
        "},
    );
    formatdoc! {"
        - name: {name}
          path: {name}/Cargo.toml
          publish: {publish}
          query: {query}
        ",
        publish = script(root, &format!("upload-{name}.sh"), &upload_body),
        query = script(root, &format!("query-{name}.sh"), &query_body),
    }
}

/// Crates at `0.4.0` in config order, each as [`crate_entry`] writes it,
/// sharing tag [`TAG`]. With [`Assets::Include`], that tag
/// carries the `linux-x64` tarball [`TARBALL`]. Returns HEAD, the tip of
/// `origin/main`.
fn crates(root: &Root<'_>, uri: &str, packages: &[(&str, Upload)], assets: Assets) -> String {
    let entries: String = packages
        .iter()
        .map(|(name, upload)| crate_entry(root, uri, name, *upload))
        .collect();
    let targets = match assets {
        Assets::Include => indoc! {"
            assets:
              linux-x64: {}
        "},
        Assets::Skip => "",
    };
    let _ = common::write_config(
        root,
        &formatdoc! {"
            packages:
            {entries}{targets}"},
    );
    common::on_default_branch(root);
    common::git(root.path(), &["rev-parse", "HEAD"])
}

fn not_found() -> ResponseTemplate {
    ResponseTemplate::new(404).set_body_json(serde_json::json!({
        "message": "Not Found",
        "documentation_url": "https://docs.github.com"
    }))
}

/// A Release as GitHub returns it, complete enough for octocrab to read:
/// release `id` for `tag` at `target`, containing `assets`.
/// octocrab reads a full asset, so a Release it reads contains none.
fn draft_full_release(
    uri: &str,
    id: u64,
    tag: &str,
    target: &str,
    assets: &[&str],
) -> serde_json::Value {
    full_release(uri, id, tag, target, &serde_json::json!(true), assets)
}

fn published_full_release(
    uri: &str,
    id: u64,
    tag: &str,
    target: &str,
    assets: &[&str],
) -> serde_json::Value {
    full_release(uri, id, tag, target, &serde_json::json!(false), assets)
}

fn full_release(
    uri: &str,
    id: u64,
    tag: &str,
    target: &str,
    draft: &serde_json::Value,
    assets: &[&str],
) -> serde_json::Value {
    serde_json::json!({
        "url": format!("{uri}/repos/acme/demo/releases/{id}"),
        "html_url": format!("https://github.com/acme/demo/releases/tag/{tag}"),
        "assets_url": format!("{uri}/repos/acme/demo/releases/{id}/assets"),
        "upload_url": format!("{uri}/upload/repos/acme/demo/releases/{id}/assets{{?name,label}}"),
        "tarball_url": null,
        "zipball_url": null,
        "id": id,
        "node_id": "R",
        "tag_name": tag,
        "target_commitish": target,
        "name": tag,
        "body": "notes",
        "draft": draft,
        "prerelease": false,
        "created_at": "2026-11-13T00:00:00Z",
        "published_at": null,
        "assets": assets
            .iter()
            .map(|name| serde_json::json!({ "name": name, "state": "uploaded" }))
            .collect::<Vec<_>>()
    })
}

/// An asset as GitHub returns it after an upload.
fn uploaded_asset(uri: &str, name: &str) -> serde_json::Value {
    serde_json::json!({
        "url": format!("{uri}/repos/acme/demo/releases/assets/9"),
        "browser_download_url": format!("https://github.com/acme/demo/releases/download/{TAG}/{name}"),
        "id": 9,
        "node_id": "A",
        "name": name,
        "label": null,
        "state": "uploaded",
        "content_type": "application/gzip",
        "size": 7,
        "digest": null,
        "download_count": 0,
        "created_at": "2026-11-13T00:00:00Z",
        "updated_at": "2026-11-13T00:00:00Z",
        "uploader": null
    })
}

/// The tag ref GitHub answers with once tag `tag` names `sha`.
fn tag_ref(tag: &str, sha: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "ref": format!("refs/tags/{tag}"),
        "node_id": "R",
        "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{tag}"),
        "object": {
            "type": "commit",
            "sha": sha,
            "url": format!("https://api.github.com/repos/acme/demo/git/commits/{sha}")
        }
    }))
}

/// Tag `tag` missing for the first `missing` reads, then naming `sha`, as
/// GitHub serves a tag once publishing the draft created it.
async fn tag_after(server: &MockServer, tag: &str, sha: &str, missing: u64) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(not_found())
        .up_to_n_times(missing)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(tag_ref(tag, sha))
        .mount(server)
        .await;
}

/// `GET /releases` answering `releases`, the only listing that shows drafts.
async fn listed(server: &MockServer, releases: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(releases))
        .mount(server)
        .await;
}

/// The draft `id` as `GET /releases/{id}` returns it, and the update that
/// publishes it.
async fn draft_to_publish(server: &MockServer, id: u64, head: &str, assets: &[&str]) {
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/{id}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(draft_full_release(&uri, id, TAG, head, assets)),
        )
        .mount(server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!("/repos/acme/demo/releases/{id}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(published_full_release(
                &uri,
                id,
                TAG,
                head,
                &[],
            )),
        )
        .mount(server)
        .await;
}

/// Mount on `server` a GitHub with no tag and no Release for [`TAG`]. It
/// takes a new draft (id 1), an upload of each of `assets` to it, and the
/// update that publishes it, and serves the tag at `head` once the plan and
/// the run have read it missing. Every `/__upload/{name}` answers 200.
/// Each upload reads the draft by id once before the read that publishes it
/// sees the assets.
async fn new_release(server: &MockServer, head: &str, assets: &[&str]) {
    let uri = server.uri();
    tag_after(server, TAG, head, 2).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(not_found())
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(draft_full_release(
            &uri,
            1,
            TAG,
            head,
            &[],
        )))
        .mount(server)
        .await;
    if !assets.is_empty() {
        Mock::given(method("GET"))
            .and(path("/repos/acme/demo/releases/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(draft_full_release(
                &uri,
                1,
                TAG,
                head,
                &[],
            )))
            .up_to_n_times(u64::try_from(assets.len()).unwrap())
            .mount(server)
            .await;
        for name in assets {
            Mock::given(method("POST"))
                .and(path("/upload/repos/acme/demo/releases/1/assets"))
                .and(query_param("name", *name))
                .respond_with(ResponseTemplate::new(201).set_body_json(uploaded_asset(&uri, name)))
                .mount(server)
                .await;
        }
    }
    draft_to_publish(server, 1, head, assets).await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/__upload/[a-z]+$"))
        .respond_with(ResponseTemplate::new(200))
        .mount(server)
        .await;
}

/// The directory `--assets-dir` names, containing each of `names`.
fn tarballs<'suite>(suite: &'suite Suite, name: &str, names: &[&str]) -> Root<'suite> {
    let dir = suite.scenario(name);
    for asset in names {
        dir.file(asset, "tarball");
    }
    dir
}

/// Each request the mock received, as its method and path.
async fn requests(server: &MockServer) -> Vec<(String, String)> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| (request.method.to_string(), request.url.path().to_owned()))
        .collect()
}

/// Where the first request with `method` to `path` sits among `seen`.
fn first(seen: &[(String, String)], method: &str, path: &str) -> usize {
    seen.iter()
        .position(|(by, to)| by == method && to == path)
        .unwrap_or_else(|| panic!("no {method} {path} in {seen:?}"))
}

/// Whether `seen` has a request with `method` whose path starts with
/// `prefix`.
fn sent(seen: &[(String, String)], method: &str, prefix: &str) -> bool {
    seen.iter()
        .any(|(by, to)| by == method && to.starts_with(prefix))
}

/// `release` with `--color never` and `args`, against `server`.
fn release(root: &Path, server: &MockServer, args: &[&str]) -> Output {
    let mut all = vec!["release", "--color", "never"];
    all.extend(args);
    run(root, server, &all)
}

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
    let stderr = String::from_utf8_lossy(&output.stderr)
        .replace(&dir.path().display().to_string(), "<assets-dir>");
    insta::assert_snapshot!(stderr, @"
    ver: --assets-dir <assets-dir> lacks
    core_0.4.0_linux_x64.tar.gz, which the release declares; build them with release
    asset, or pass --skip-assets to release without them
    ");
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

/// A stock cargo crate `demo` at `0.4.0`, whose upload check reads the
/// crates.io index, with its changelog section, and `.ctl/ver.yaml` containing
/// `top` before its packages. Committed as the tip of `main`; returns HEAD.
fn proof_crate(root: &Root<'_>, top: &str) -> String {
    let _ = common::write_config(
        root,
        &formatdoc! {"
            {top}packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file("Cargo.toml", manifest("0.4.0"));
    root.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 0.4.0

            - First.
        "},
    );
    common::on_default_branch(root);
    common::git(root.path(), &["rev-parse", "HEAD"])
}

/// A crates.io whose index lists `demo` 0.4.0, so no upload runs, and whose
/// API lists `owners` as the crate's user owners and a token upload as its
/// newest version. Returns the index and the API, two servers, so a test can
/// tell which one a request reached.
async fn crates_io(owners: &[&str]) -> (MockServer, MockServer) {
    let index = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/de/mo/demo"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                serde_json::json!({ "name": "demo", "vers": "0.4.0" }).to_string(),
            ),
        )
        .mount(&index)
        .await;
    let api = MockServer::start().await;
    let users: Vec<serde_json::Value> = owners
        .iter()
        .enumerate()
        .map(|(id, login)| {
            serde_json::json!({
                "id": id,
                "login": login,
                "kind": "user",
                "url": format!("https://github.com/{login}"),
                "name": null,
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/crates/demo"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "crate": { "trustpub_only": true } })),
        )
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo/owners"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "users": users })),
        )
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo/versions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "versions": [{ "num": "0.4.0", "trustpub_data": null }],
            "meta": { "total": 1, "next_page": null },
        })))
        .mount(&api)
        .await;
    (index, api)
}

/// `release` with `args` against `github`, reading crates.io from `index`
/// and `api` through `--crates-io-index` and `--crates-io-api`. The report is
/// laid out wide, so no message wraps inside a word.
fn release_against(
    root: &Path,
    github: &MockServer,
    (index, api): &(MockServer, MockServer),
    args: &[&str],
) -> Output {
    off_actions()
        .current_dir(root)
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", github.uri())
        .env("COLUMNS", "400")
        .args(["release", "--color", "never"])
        .arg("--crates-io-index")
        .arg(index.uri())
        .arg("--crates-io-api")
        .arg(api.uri())
        .args(args)
        .output()
        .unwrap()
}

/// Combined stdout and stderr of `output`, uncollapsed, for snapshot review.
fn raw_output(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// stdout and stderr of `output`, with every run of whitespace one space, so
/// a message the terminal wraps still reads as one line.
fn printed(output: &Output) -> String {
    raw_output(output)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `demo` lost owner `any-victor` after the merge: the `registry` check of
/// the release proof fails, and the run stops naming the crate and the login
/// before the draft. GitHub takes no write and no upload runs.
#[tokio::test]
async fn a_missing_owner_stops_the_release_before_the_draft() {
    let suite = Suite::new("drafts-missing-owner");
    let root = suite.scenario("repo");
    let head = proof_crate(&root, "owners: [any-victor]\n");
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(root.path(), &github, &registry, &[]);
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("drafts_missing_owner_stops_release", raw_output(&output));
    let seen = requests(&github).await;
    for write in ["POST", "PATCH", "DELETE"] {
        assert!(!sent(&seen, write, "/"), "{write}: {seen:?}");
    }
    assert!(!sent(&seen, "GET", "/__upload/"), "{seen:?}");
}

/// With the default `release_checks` and no `VERCTL_OWNER_TOKEN`, the run
/// proves `registry`, reports `trust` as skipped naming the variable, and
/// goes on to release. No request reads the trusted publishers.
#[tokio::test]
async fn trust_is_skipped_without_the_owner_token() {
    let suite = Suite::new("drafts-trust-skipped");
    let root = suite.scenario("repo");
    let head = proof_crate(&root, "owners: [any-victor]\n");
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["any-victor"]).await;
    let output = release_against(root.path(), &github, &registry, &[]);
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains("skipped trust, VERCTL_OWNER_TOKEN is unset"),
        "{said}"
    );
    let asked = requests(&registry.1).await;
    assert!(sent(&asked, "GET", "/crates/demo/owners"), "{asked:?}");
    assert!(
        !sent(&asked, "GET", "/trusted_publishing/github_configs"),
        "{asked:?}"
    );
    let seen = requests(&github).await;
    assert!(
        sent(&seen, "PATCH", "/repos/acme/demo/releases/1"),
        "{seen:?}"
    );
}

/// `release_checks: []` turns the proof off: the run releases, and the
/// crates.io API receives no request.
#[tokio::test]
async fn an_empty_release_checks_runs_no_proof() {
    let suite = Suite::new("drafts-empty-release-checks");
    let root = suite.scenario("repo");
    let head = proof_crate(
        &root,
        indoc! {"
            owners: [any-victor]
            release_checks: []
        "},
    );
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(root.path(), &github, &registry, &[]);
    assert!(output.status.success(), "{output:?}");
    let asked = requests(&registry.1).await;
    assert!(asked.is_empty(), "{asked:?}");
    let seen = requests(&github).await;
    assert!(sent(&seen, "POST", "/repos/acme/demo/releases"), "{seen:?}");
}

/// Fail unless every request in `seen` read, so a dry run made no write: no
/// draft, no upload, no tag, no update.
fn assert_only_reads(seen: &[(String, String)]) {
    assert!(seen.iter().all(|(by, _)| by == "GET"), "{seen:?}");
    assert!(!sent(seen, "GET", "/__upload/"), "{seen:?}");
}

/// `release --dry-run` with a missing owner lists the package still to
/// release, fails the same `registry` check naming the crate, and writes
/// nothing.
#[tokio::test]
async fn a_dry_run_runs_the_proof() {
    let suite = Suite::new("drafts-dry-run-proof");
    let root = suite.scenario("repo");
    let head = proof_crate(&root, "owners: [any-victor]\n");
    let github = MockServer::start().await;
    new_release(&github, &head, &[]).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(
        root.path(),
        &github,
        &registry,
        &["--dry-run", "--format", "pretty"],
    );
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("drafts_dry_run_missing_owner", raw_output(&output));
    assert_only_reads(&requests(&github).await);
    assert_only_reads(&requests(&registry.0).await);
    assert_only_reads(&requests(&registry.1).await);
}

/// A failed release proof stops the dry run as it stops the release: the
/// report shows the proof's rows and no later read refuses first, so a tag at
/// another commit is not reached.
#[tokio::test]
async fn a_failed_proof_stops_a_dry_run_before_the_tag_read() {
    let suite = Suite::new("drafts-failed-proof-stops-dry-run");
    let repo = TestRepo::init(suite.scenario("repo"));
    let older = proof_crate(repo.root(), "owners: [any-victor]\n");
    repo.file("README", "later\n");
    let head = repo.commit("docs: later");
    repo.git(&["update-ref", "refs/remotes/origin/main", &head]);
    let github = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.4.0"))
        .respond_with(tag_ref("v0.4.0", &older))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.4.0"))
        .respond_with(not_found())
        .mount(&github)
        .await;
    listed(&github, serde_json::json!([])).await;
    let registry = crates_io(&["alice"]).await;
    let output = release_against(repo.path(), &github, &registry, &["--dry-run"]);
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("drafts_failed_proof_stops_dry_run", raw_output(&output));
    assert_only_reads(&requests(&github).await);
}

/// A tag at another commit fails the dry run as it fails the run, with the
/// same message, before any upload or write.
#[tokio::test]
async fn a_dry_run_fails_on_a_tag_at_another_commit() {
    let suite = Suite::new("drafts-dry-run-tag-other-commit");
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
    let output = release(repo.path(), &server, &["--dry-run"]);
    assert!(!output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains(&format!("tag {TAG} names {older}, not HEAD {head}")),
        "{said}"
    );
    assert_only_reads(&requests(&server).await);
}

/// A workflow change at the default branch fails the dry run with the
/// workflow message, before any token or read, and `--allow-workflow-change`
/// lets it plan the release and list the proof it went past.
#[tokio::test]
async fn a_dry_run_fails_on_a_workflow_change_unless_allowed() {
    let suite = Suite::new("drafts-dry-run-workflow-change");
    let repo = TestRepo::init(suite.scenario("repo"));
    let server = MockServer::start().await;
    crates(
        repo.root(),
        &server.uri(),
        &[("core", Upload::Succeeds)],
        Assets::Skip,
    );
    repo.file(".github/workflows/ci.yml", "on: push\n");
    let at_release = repo.commit("ci: push");
    repo.file(".github/workflows/ci.yml", "on: [push, pull_request]\n");
    let tip = repo.commit("ci: run on pull requests");
    repo.git(&["update-ref", "refs/remotes/origin/main", &tip]);
    repo.git(&["checkout", "-q", "--detach", &at_release]);
    new_release(&server, &at_release, &[]).await;
    let refused = release(repo.path(), &server, &["--dry-run"]);
    assert!(!refused.status.success(), "{refused:?}");
    let redact = |text: String| {
        text.replace(&at_release, "<at-release>")
            .replace(&tip, "<tip>")
            .replace(&at_release[..7], "<at-release-short>")
            .replace(&tip[..7], "<tip-short>")
    };
    insta::assert_snapshot!(
        redact(String::from_utf8_lossy(&refused.stderr).into_owned()),
        @"
    ver: release refuses this commit: .github/workflows/ at HEAD
    <at-release> differs from the default branch at
    <tip>; pass --allow-workflow-change to
    release anyway
    "
    );
    assert_eq!(requests(&server).await, Vec::<(String, String)>::new());
    let allowed = release(
        repo.path(),
        &server,
        &["--dry-run", "--allow-workflow-change"],
    );
    assert!(allowed.status.success(), "{allowed:?}");
    insta::assert_snapshot!(
        "drafts_dry_run_allowed_workflow_change",
        redact(raw_output(&allowed))
    );
    assert_only_reads(&requests(&server).await);
}

/// The dry run's report as JSON, in `root` against `server`.
fn dry_run_json(root: &Path, server: &MockServer) -> serde_json::Value {
    let output = run(
        root,
        server,
        &[
            "--format",
            "json",
            "--color",
            "never",
            "release",
            "--dry-run",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// A version the registry lists is reported as present and plans no upload,
/// and the crate it still lacks is planned.
#[tokio::test]
async fn a_dry_run_reports_a_listed_version_as_present() {
    let suite = Suite::new("drafts-dry-run-listed-present");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed), ("app", Upload::Succeeds)],
        Assets::Skip,
    );
    new_release(&server, &head, &[]).await;
    let report = dry_run_json(root.path(), &server);
    assert_eq!(report["outcome"], "released");
    let packages = report["packages"].as_array().unwrap();
    let rows: Vec<(&str, &serde_json::Value)> = packages
        .iter()
        .map(|row| (row["name"].as_str().unwrap(), &row["note"]))
        .collect();
    assert_eq!(
        rows,
        [
            ("core", &serde_json::json!("already")),
            ("app", &serde_json::Value::Null)
        ]
    );
    assert_eq!(
        report["releases"],
        serde_json::json!(["would create v0.4.0"])
    );
    assert_only_reads(&requests(&server).await);
}

/// A Release published at HEAD that lacks a declared tarball is reported as
/// completed, not created, and the run needs no `--assets-dir` to say so.
#[tokio::test]
async fn a_dry_run_reports_a_published_release_as_completed() {
    let suite = Suite::new("drafts-dry-run-published-completed");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates(
        &root,
        &server.uri(),
        &[("core", Upload::Listed)],
        Assets::Include,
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
    let report = dry_run_json(root.path(), &server);
    assert_eq!(
        report["releases"],
        serde_json::json!(["would complete v0.4.0"])
    );
    assert_only_reads(&requests(&server).await);
}

/// The dry run reads GitHub as the run does, so it fails without a token and
/// names the variable, before any request.
#[tokio::test]
async fn a_dry_run_without_a_token_fails_naming_it() {
    let suite = Suite::new("drafts-dry-run-no-token");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    crates(
        &root,
        &server.uri(),
        &[("core", Upload::Succeeds)],
        Assets::Skip,
    );
    let output = off_actions()
        .current_dir(root.path())
        .env("GITHUB_API_URL", server.uri())
        .args(["release", "--color", "never", "--dry-run"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("GITHUB_TOKEN"), "{stderr}");
    assert_eq!(requests(&server).await, Vec::<(String, String)>::new());
}

/// [`crates`] with the `linux-x64` tarball and a packslip manifest that git
/// tracks, so the Release also declares the bundle.
fn crates_with_a_packslip(root: &Root<'_>, uri: &str, packages: &[(&str, Upload)]) -> String {
    let entries: String = packages
        .iter()
        .map(|(name, upload)| crate_entry(root, uri, name, *upload))
        .collect();
    root.file("packslip.toml", "bin = [\"core\"]\n");
    let _ = common::write_config(
        root,
        &formatdoc! {"
            packages:
            {entries}assets:
              linux-x64: {{}}
            packslip: {{ manifest: packslip.toml }}
        "},
    );
    common::on_default_branch(root);
    common::git(root.path(), &["rev-parse", "HEAD"])
}

/// The bundle is the one declared asset no asset job builds.
const BUNDLE: &str = "packslip.sigstore.json";

/// With the bundle in `--assets-dir`, the run uploads it with the tarball and
/// publishes the draft, as for any declared asset.
#[tokio::test]
async fn the_bundle_is_uploaded_with_the_tarball_and_the_draft_published() {
    let suite = Suite::new("drafts-bundle-uploaded");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates_with_a_packslip(&root, &server.uri(), &[("core", Upload::Succeeds)]);
    new_release(&server, &head, &[TARBALL, BUNDLE]).await;
    let dir = tarballs(&suite, "assets", &[TARBALL, BUNDLE]);
    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");
    let seen = requests(&server).await;
    let uploads = seen
        .iter()
        .filter(|(by, to)| by == "POST" && to == "/upload/repos/acme/demo/releases/1/assets")
        .count();
    assert_eq!(uploads, 2, "{seen:?}");
    let upload = first(&seen, "GET", "/__upload/core");
    let publish = first(&seen, "PATCH", "/repos/acme/demo/releases/1");
    assert!(upload < publish, "{seen:?}");
}

/// Without the bundle, the run uploads the tarball and the registry
/// package, then leaves the draft with no publish and no tag, and warns.
#[tokio::test]
async fn a_missing_bundle_leaves_the_draft_and_warns() {
    let suite = Suite::new("drafts-missing-bundle");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates_with_a_packslip(&root, &server.uri(), &[("core", Upload::Succeeds)]);
    new_release(&server, &head, &[TARBALL]).await;
    let dir = tarballs(&suite, "assets", &[TARBALL]);
    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains(&format!(
            "draft https://github.com/acme/demo/releases/tag/{TAG} lacks {BUNDLE}"
        )),
        "{said}"
    );
    let seen = requests(&server).await;
    first(&seen, "POST", "/upload/repos/acme/demo/releases/1/assets");
    first(&seen, "GET", "/__upload/core");
    assert!(
        !sent(&seen, "PATCH", "/repos/acme/demo/releases/1"),
        "{seen:?}"
    );
    let tag = format!("/repos/acme/demo/git/ref/tags/{TAG}");
    let reads = seen
        .iter()
        .filter(|(by, to)| by == "GET" && *to == tag)
        .count();
    assert_eq!(reads, 2, "only the plan and the run read the tag: {seen:?}");
}

/// A draft that contains every tarball but not the bundle is still pending,
/// and the plan names the manifest and the attestation mode the signing step
/// reads.
#[tokio::test]
async fn a_draft_without_its_bundle_is_planned_with_signing_fields() {
    let suite = Suite::new("drafts-without-bundle-planned");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let head = crates_with_a_packslip(&root, &server.uri(), &[("core", Upload::Listed)]);
    let uri = server.uri();
    tag_after(&server, TAG, &head, 3).await;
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
    let written = plan(&root, &server)
        .replace(&head, "<head>")
        .replace(env!("CARGO_PKG_VERSION"), "<version>");
    insta::assert_snapshot!("drafts_without_bundle_signing_fields", written);
}

/// The two tarballs of a packslip over two targets, the macOS one with a host
/// minimum.
const MACOS: &str = "demo_1.2.0_macos_arm64.tar.gz";
const LINUX: &str = "demo_1.2.0_linux_x64.tar.gz";

/// The SHA-256 of the one-byte file `b`.
const SHA_B: &str = "3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d";

/// A stand-in for packslip. `verify` records its argv and prints the
/// `report.json` beside it. Any other verb records its argv and a copy of
/// the release.toml, then writes the bundle into `--out`.
const PACKSLIP_STUB: &str = indoc! {r#"
    #!/bin/sh
    record="$(dirname "$0")/record"
    mkdir -p "$record"
    if [ "$1" = verify ]; then
      printf '%s\n' "$@" > "$record/verify-args"
      cat "$(dirname "$0")/report.json"
      exit 0
    fi
    printf '%s\n' "$@" > "$record/args"
    prev=""
    for arg in "$@"; do
      if [ "$prev" = --manifest ]; then cp "$arg" "$record/release.toml"; fi
      if [ "$prev" = --out ]; then out="$arg"; fi
      prev="$arg"
    done
    printf '{}' > "$out/packslip.sigstore.json"
"#};

/// A repository whose packslip lists a tarball for each of two targets, with
/// the stub on a `bin` directory beside it. The built macOS tarball is in
/// `assets`, so a run has to download the Linux one from the draft.
fn two_target_packslip<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
            packslip: { manifest: packslip.toml }
            assets:
              darwin-arm64:
                packslip:
                  requires: { os_min: "11.0" }
              linux-x64: {}
        "#},
    );
    let stub = repo.root().file("bin/packslip", PACKSLIP_STUB);
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    repo.file("Cargo.toml", manifest("1.2.0"))
        .file("packslip.toml", "bin = [\"demo\"]\n")
        .file(
            "bin/report.json",
            serde_json::json!({
                "artifacts": [
                    { "name": MACOS, "requires": { "os_min": "11.0" } },
                    { "name": LINUX },
                ]
            })
            .to_string(),
        )
        .file(format!("assets/{MACOS}"), "a");
    let _ = repo.commit("chore: packslip");
    repo
}

/// The bearer token the runner gives the job for its OIDC token request.
const REQUEST_TOKEN: &str = "request-bearer";

/// The `job_workflow_ref` claim of the OIDC token the mock issues.
const WORKFLOW_REF: &str = "acme/demo/.github/workflows/release.yml@refs/tags/v1.2.0";

/// GitHub with a draft of `v1.2.0` that has the Linux tarball. It reports the
/// tarball with `digest` and serves the byte `b`. It also issues the job's
/// OIDC token for the audience `sigstore`, naming [`WORKFLOW_REF`].
async fn github_with_the_linux_tarball(digest: &str) -> MockServer {
    let server = MockServer::start().await;
    let uri = server.uri();
    let payload =
        URL_SAFE_NO_PAD.encode(serde_json::json!({ "job_workflow_ref": WORKFLOW_REF }).to_string());
    Mock::given(method("GET"))
        .and(path("/oidc"))
        .and(query_param("audience", "sigstore"))
        .and(header("authorization", format!("Bearer {REQUEST_TOKEN}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "value": format!("e30.{payload}.c2ln") })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v1.2.0"))
        .respond_with(not_found())
        .mount(&server)
        .await;
    let mut draft = draft_full_release(&uri, 1, "v1.2.0", "abc", &[]);
    draft["assets"] = serde_json::json!([{
        "name": LINUX,
        "state": "uploaded",
        "url": format!("{uri}/repos/acme/demo/releases/assets/9"),
        "digest": format!("sha256:{digest}")
    }]);
    listed(&server, serde_json::json!([draft])).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/assets/9"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes("b"))
        .mount(&server)
        .await;
    server
}

/// `release packslip` against `server`, with the stub first on PATH.
fn release_packslip(root: &Path, server: &MockServer) -> Output {
    off_actions()
        .current_dir(root)
        .args(["release", "packslip"])
        .env(
            "PATH",
            format!(
                "{}:{}",
                root.join("bin").display(),
                env::var("PATH").unwrap_or_default()
            ),
        )
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", server.uri())
        .env(
            "ACTIONS_ID_TOKEN_REQUEST_URL",
            format!("{}/oidc?api-version=2.0", server.uri()),
        )
        .env("ACTIONS_ID_TOKEN_REQUEST_TOKEN", REQUEST_TOKEN)
        .env("VERCTL_TAG", "v1.2.0")
        .env("VERCTL_RELEASE_VERSION", "1.2.0")
        .env("VERCTL_COMMIT", "0123456789abcdef0123456789abcdef01234567")
        .env("VERCTL_ASSETS_DIR", root.join("assets"))
        .output()
        .unwrap()
}

/// The names in `dir`, sorted, so a leftover folder shows.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A rerun finds the Linux tarball on the draft and the macOS one in the
/// directory. Afterwards the directory has both, and the release.toml has an
/// entry for each, the macOS one with its target's table.
#[tokio::test]
async fn a_rerun_downloads_the_tarball_the_draft_has_and_lists_both() {
    let suite = Suite::new("drafts-rerun-downloads-tarball");
    let repo = two_target_packslip(&suite, "repo");
    let server = github_with_the_linux_tarball(SHA_B).await;
    let output = release_packslip(repo.path(), &server);
    assert!(output.status.success(), "{output:?}");
    let assets = repo.path().join("assets");
    assert_eq!(fs::read_to_string(assets.join(LINUX)).unwrap(), "b");
    assert_eq!(fs::read_to_string(assets.join(MACOS)).unwrap(), "a");
    assert!(assets.join("packslip.sigstore.json").is_file());
    assert_eq!(
        names(&assets),
        [LINUX, MACOS, "packslip.sigstore.json"],
        "no download folder is left"
    );
    let recorded = repo.root().read("bin/record/release.toml");
    assert_eq!(
        recorded.replace(assets.to_str().unwrap(), "ASSETS"),
        indoc! {r#"
            bin = ["demo"]

            [[artifact]]
            path = "ASSETS/demo_1.2.0_macos_arm64.tar.gz"
            requires = { os_min = "11.0" }

            [[artifact]]
            path = "ASSETS/demo_1.2.0_linux_x64.tar.gz"
        "#}
    );
}

/// A keyless run verifies the bundle against the issuer and the exact
/// certificate identity of the workflow the job's OIDC token names, and passes
/// no `--source-repository`, which packslip refuses beside `--identity`.
#[tokio::test]
async fn a_keyless_run_verifies_the_workflow_the_oidc_token_names() {
    let suite = Suite::new("drafts-keyless-verifies");
    let repo = two_target_packslip(&suite, "repo");
    let server = github_with_the_linux_tarball(SHA_B).await;
    let output = release_packslip(repo.path(), &server);
    assert!(output.status.success(), "{output:?}");
    let verify = repo.root().read("bin/record/verify-args");
    let assets = repo.path().join("assets");
    assert_eq!(
        verify.replace(assets.to_str().unwrap(), "ASSETS"),
        indoc! {"
            verify
            --json
            --issuer
            https://token.actions.githubusercontent.com
            --identity
            https://github.com/acme/demo/.github/workflows/release.yml@refs/tags/v1.2.0
            ASSETS/packslip.sigstore.json
        "}
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!format!("{stdout}{stderr}").contains(REQUEST_TOKEN));
}

/// A download that hashes to something else than the digest GitHub reports
/// fails by the tarball's name, packslip never runs, and the assets directory
/// keeps neither the tarball nor a download folder.
#[tokio::test]
async fn a_digest_mismatch_fails_before_packslip_runs() {
    let suite = Suite::new("drafts-digest-mismatch");
    let repo = two_target_packslip(&suite, "repo");
    let server = github_with_the_linux_tarball(&"0".repeat(64)).await;
    let output = release_packslip(repo.path(), &server);
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: demo_1.2.0_linux_x64.tar.gz from the draft v1.2.0 hashes to
    3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d, not the
    0000000000000000000000000000000000000000000000000000000000000000 GitHub reports
    ");
    assert!(!repo.path().join("bin/record").exists());
    assert!(!repo.path().join("assets").join(LINUX).exists());
    assert_eq!(
        names(&repo.path().join("assets")),
        [MACOS],
        "no download folder is left"
    );
}

/// A tarball that is neither in the directory nor on the draft fails the run
/// by its name.
#[tokio::test]
async fn a_tarball_on_neither_side_fails_by_name() {
    let suite = Suite::new("drafts-tarball-neither-side");
    let repo = two_target_packslip(&suite, "repo");
    fs::remove_file(repo.path().join("assets").join(MACOS)).unwrap();
    let server = github_with_the_linux_tarball(SHA_B).await;
    let output = release_packslip(repo.path(), &server);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr)
        .replace(&repo.path().display().to_string(), "<repo>");
    insta::assert_snapshot!(stderr, @"
    ver: demo_1.2.0_macos_arm64.tar.gz are neither in
    <repo>/assets nor on the draft
    v1.2.0
    ");
    assert!(!repo.path().join("bin/record").exists());
}

/// A manifest git does not track fails the load, naming the field and the
/// path.
#[tokio::test]
async fn an_untracked_packslip_manifest_fails_the_load() {
    let suite = Suite::new("drafts-untracked-packslip");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    crates_with_a_packslip(&root, &server.uri(), &[("core", Upload::Listed)]);
    common::git(root.path(), &["rm", "--cached", "-q", "packslip.toml"]);
    let output = run(root.path(), &server, &["status"]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("packslip.manifest: packslip.toml"),
        "{stderr}"
    );
}

/// `release --assets-dir` uploads both built tarballs and external raw assets
/// with their inferred `Content-Type` headers into the draft and publishes it.
#[tokio::test]
async fn release_uploads_external_raw_pkg_and_tarball_into_draft_and_publishes() {
    let suite = Suite::new("drafts-external-raw-pkg");
    let root = suite.scenario("repo");
    let server = MockServer::start().await;
    let entry = crate_entry(&root, &server.uri(), "core", Upload::Succeeds);
    let _ = common::write_config(
        &root,
        &formatdoc! {"
            packages:
            {entry}assets:
              linux-x64: {{}}
              macos-pkg:
                format: raw
                external: true
                name: App.pkg
        "},
    );
    common::on_default_branch(&root);
    let head = common::git(root.path(), &["rev-parse", "HEAD"]);
    new_release(&server, &head, &[TARBALL, "App.pkg"]).await;
    let dir = tarballs(&suite, "assets", &[TARBALL, "App.pkg"]);

    let output = release(
        root.path(),
        &server,
        &["--assets-dir", dir.path().to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");

    let received = server.received_requests().await.unwrap();
    let mut uploads: Vec<(String, String)> = received
        .iter()
        .filter(|req| {
            req.method == "POST" && req.url.path() == "/upload/repos/acme/demo/releases/1/assets"
        })
        .map(|req| {
            let name = req
                .url
                .query_pairs()
                .find(|(key, _)| key == "name")
                .map_or_default(|(_, value)| value.into_owned());
            let content_type = req
                .headers
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .map_or_default(str::to_owned);
            (name, content_type)
        })
        .collect();
    uploads.sort();
    assert_eq!(
        uploads,
        [
            ("App.pkg".to_owned(), "application/octet-stream".to_owned()),
            (TARBALL.to_owned(), "application/gzip".to_owned()),
        ]
    );
    let seen = requests(&server).await;
    assert!(
        sent(&seen, "PATCH", "/repos/acme/demo/releases/1"),
        "{seen:?}"
    );
}
