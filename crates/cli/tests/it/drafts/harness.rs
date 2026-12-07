use std::path::Path;
use std::process::Output;

use indoc::{formatdoc, indoc};
use verctl::pending::Assets;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{manifest, run};
use crate::common;
use crate::common::mocks::{github_not_found as not_found, tag_ref};
use crate::common::{Root, Suite, off_actions};

/// How a test package's upload behaves.
#[derive(Clone, Copy)]
pub(super) enum Upload {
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
pub(super) const TAG: &str = "v0.4.0";

/// The tarball the order tests declare.
pub(super) const TARBALL: &str = "core_0.4.0_linux_x64.tar.gz";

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
pub(super) fn crate_entry(root: &Root<'_>, uri: &str, name: &str, upload: Upload) -> String {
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
pub(super) fn crates(
    root: &Root<'_>,
    uri: &str,
    packages: &[(&str, Upload)],
    assets: Assets,
) -> String {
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

/// A Release as GitHub returns it, complete enough for octocrab to read:
/// release `id` for `tag` at `target`, containing `assets`.
/// octocrab reads a full asset, so a Release it reads contains none.
pub(super) fn draft_full_release(
    uri: &str,
    id: u64,
    tag: &str,
    target: &str,
    assets: &[&str],
) -> serde_json::Value {
    full_release(uri, id, tag, target, &serde_json::json!(true), assets)
}

pub(super) fn published_full_release(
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
pub(super) fn uploaded_asset(uri: &str, name: &str) -> serde_json::Value {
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

/// Tag `tag` missing for the first `missing` reads, then naming `sha`, as
/// GitHub serves a tag once publishing the draft created it.
pub(super) async fn tag_after(server: &MockServer, tag: &str, sha: &str, missing: u64) {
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
pub(super) async fn listed(server: &MockServer, releases: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(releases))
        .mount(server)
        .await;
}

/// The draft `id` as `GET /releases/{id}` returns it, and the update that
/// publishes it.
pub(super) async fn draft_to_publish(server: &MockServer, id: u64, head: &str, assets: &[&str]) {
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
pub(super) async fn new_release(server: &MockServer, head: &str, assets: &[&str]) {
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
pub(super) fn tarballs<'suite>(suite: &'suite Suite, name: &str, names: &[&str]) -> Root<'suite> {
    let dir = suite.scenario(name);
    for asset in names {
        dir.file(asset, "tarball");
    }
    dir
}

/// Each request the mock received, as its method and path.
pub(super) async fn requests(server: &MockServer) -> Vec<(String, String)> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| (request.method.to_string(), request.url.path().to_owned()))
        .collect()
}

/// Where the first request with `method` to `path` sits among `seen`.
pub(super) fn first(seen: &[(String, String)], method: &str, path: &str) -> usize {
    seen.iter()
        .position(|(by, to)| by == method && to == path)
        .unwrap_or_else(|| panic!("no {method} {path} in {seen:?}"))
}

/// Whether `seen` has a request with `method` whose path starts with
/// `prefix`.
pub(super) fn sent(seen: &[(String, String)], method: &str, prefix: &str) -> bool {
    seen.iter()
        .any(|(by, to)| by == method && to.starts_with(prefix))
}

/// `release` with `--color never` and `args`, against `server`.
pub(super) fn release(root: &Path, server: &MockServer, args: &[&str]) -> Output {
    let mut all = vec!["release", "--color", "never"];
    all.extend(args);
    run(root, server, &all)
}

/// A stock cargo crate `demo` at `0.4.0`, whose upload check reads the
/// crates.io index, with its changelog section, and `.ctl/ver.yaml` containing
/// `top` before its packages. Committed as the tip of `main`; returns HEAD.
pub(super) fn proof_crate(root: &Root<'_>, top: &str) -> String {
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
pub(super) async fn crates_io(owners: &[&str]) -> (MockServer, MockServer) {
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
pub(super) fn release_against(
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

/// Fail unless every request in `seen` read, so a dry run made no write: no
/// draft, no upload, no tag, no update.
pub(super) fn assert_only_reads(seen: &[(String, String)]) {
    assert!(seen.iter().all(|(by, _)| by == "GET"), "{seen:?}");
    assert!(!sent(seen, "GET", "/__upload/"), "{seen:?}");
}

/// [`crates`] with the `linux-x64` tarball and a packslip manifest that git
/// tracks, so the Release also declares the bundle.
pub(super) fn crates_with_a_packslip(
    root: &Root<'_>,
    uri: &str,
    packages: &[(&str, Upload)],
) -> String {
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
