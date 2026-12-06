use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Output;
use std::{env, fs};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use indoc::{formatdoc, indoc};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::fixtures::{
    TAG, TARBALL, Upload, crate_entry, crates_with_a_packslip, draft_full_release, first, listed,
    new_release, release, requests, sent, tarballs,
};
use super::{manifest, run};
use crate::common;
use crate::common::mocks::github_not_found as not_found;
use crate::common::{SnapshotScope, Suite, TestRepo, off_actions, printed};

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
    let _guard = SnapshotScope::new()
        .path(repo.path(), "<repo>")
        .bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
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
