use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use indoc::indoc;
use reqwest::header::{HeaderMap, HeaderValue, WWW_AUTHENTICATE};
use rstest::rstest;
use serde_json::json;
use tokio::task::spawn_blocking;
use verctl_test_support::Suite;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::sha1::sha1_hex;
use super::{
    GITHUB_TRUST_PUBLISH, GithubTrustedPublisher, NpmPublishOutcome, NpmVersionLifecycle,
    WebAuthUrls, clean_npm_version, escaped_package_name, escaped_package_path,
    extract_otp_challenge, inspect_packed_tarball, is_otp_challenge, is_valid_npm_package_name,
    npm_create_github_trust, npm_exchange_oidc_token, npm_list_trust, npm_oidc_audience,
    npm_packument_lists, npm_publish, npm_version_ready, npm_version_status, poll_web_token,
    request_login_urls, rewrite_registry_done_url,
};
use crate::lookup::Unavailable;
use crate::{CRATES_IO_INDEX, Check};

fn make_npm_tarball(dir: &Path, filename: &str, files: &[(&str, &str)]) -> PathBuf {
    let out = dir.join(filename);
    let file = File::create(&out).unwrap();
    let gz = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(gz);
    for (rel, body) in files {
        let mut header = tar::Header::new_gnu();
        let bytes = body.as_bytes();
        header.set_size(u64::try_from(bytes.len()).unwrap());
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("package/{rel}"), bytes)
            .unwrap();
    }
    let gz = builder.into_inner().unwrap();
    gz.finish().unwrap();
    out
}

#[rstest]
#[case::empty(b"", "da39a3ee5e6b4b0d3255bfef95601890afd80709")]
#[case::short(b"abc", "a9993e364706816aba3e25717850c26c9cd0d89d")]
#[case::two_block(
    b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
    "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
)]
fn sha1_matches_standard_vectors(#[case] input: &[u8], #[case] expected: &str) {
    assert_eq!(sha1_hex(input), expected, "sha1 digest");
}

#[rstest]
#[case::unscoped("demo", true)]
#[case::scoped("@victor-software-house/libghostty-vt-wasm", true)]
#[case::url_injection("https://evil.test/pkg", false)]
#[case::backslash_traversal("@scope/a\\b", false)]
#[case::dot_prefix(".hidden", false)]
#[case::uppercase("@Scope/Pkg", false)]
#[case::double_slash("@scope/a/b", false)]
fn npm_package_name_validation_blocks_ssrf_and_invalid_names(
    #[case] name: &str,
    #[case] valid: bool,
) {
    assert_eq!(is_valid_npm_package_name(name), valid, "name {name:?}");
}

#[rstest]
#[case::plain("1.2.3", "1.2.3")]
#[case::v_prefix("v1.2.3", "1.2.3")]
#[case::build_meta("1.2.3-rc.1+build.9", "1.2.3-rc.1")]
fn clean_version_strips_prefix_and_build_metadata(#[case] raw: &str, #[case] expected: &str) {
    assert_eq!(clean_npm_version(raw).unwrap(), expected, "cleaned version");
}

#[test]
fn escaping_and_audience_handle_scoped_packages_and_registries() {
    assert_eq!(escaped_package_name("demo"), "demo", "unscoped");
    assert_eq!(
        escaped_package_path("@victor-software-house/libghostty-vt-wasm"),
        "/@victor-software-house%2flibghostty-vt-wasm",
        "scoped path"
    );
    assert_eq!(
        npm_oidc_audience("https://registry.npmjs.org").unwrap(),
        "npm:registry.npmjs.org",
        "public npm audience"
    );
    assert_eq!(
        rewrite_registry_done_url(
            "https://registry.npmjs.org/-/v1/done?sessionId=abc",
            "http://127.0.0.1:4321"
        ),
        "http://127.0.0.1:4321/-/v1/done?sessionId=abc",
        "doneUrl origin rewrite"
    );
}

#[test]
fn inspect_packed_tarball_builds_pnpm_compatible_publish_document() {
    let suite = Suite::new("registry-npm-pack");
    let dir = suite.scenario("valid-tarball");
    let manifest = indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3+meta",
          "description": "Demo package",
          "patchedDependencies": { "foo@1.0.0": "patches/foo.patch" },
          "dependencies": {
            "effect": "4.2.0"
          }
        }
    "#};
    let tarball = make_npm_tarball(
        dir.path(),
        "acme-web-1.2.3.tgz",
        &[
            ("package.json", manifest),
            ("index.js", "export {};\n"),
            ("README.md", "# acme web\n"),
        ],
    );

    let mut packed = inspect_packed_tarball(
        &tarball,
        "@acme/web",
        "1.2.3+meta",
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .unwrap();

    assert_eq!(packed.version, "1.2.3", "build metadata dropped");
    assert_eq!(
        packed.document["readme"], "# acme web\n",
        "root readme extracted from tarball"
    );
    assert_eq!(
        packed.document["versions"]["1.2.3"]["readmeFilename"], "README.md",
        "version readmeFilename matches npm, pnpm, yarn, and bun"
    );
    assert_eq!(
        packed.document["versions"]["1.2.3"]["dist"]["tarball"],
        "http://registry.npmjs.org/@acme/web/-/@acme/web-1.2.3.tgz",
        "tarball URL uses http scheme per pnpm 12 / CouchDB contract"
    );
    assert!(
        packed.document["versions"]["1.2.3"]
            .get("patchedDependencies")
            .is_none(),
        "patchedDependencies stripped"
    );
    assert!(
        packed.integrity.starts_with("sha512-"),
        "sha512 SRI integrity prefix"
    );
    assert_eq!(packed.shasum.len(), 40, "sha1 hex digest length");

    packed.attach_provenance(
        "application/vnd.dev.sigstore.bundle.v0.3+json",
        r#"{"mediaType":"application/vnd.dev.sigstore.bundle.v0.3+json"}"#,
    );
    assert_eq!(
        packed.document["_attachments"]["@acme/web-1.2.3.sigstore"]["content_type"],
        "application/vnd.dev.sigstore.bundle.v0.3+json",
        "provenance bundle attachment"
    );
}

#[rstest]
#[case::workspace_range(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "dependencies": { "@acme/core": "workspace:*" }
        }
    "#},
    "@acme/web",
    "public",
    r#"packed @acme/web@1.2.3 leaked unresolved dependencies.@acme/core = "workspace:*"; refresh bun.lock before publishing"#
)]
#[case::catalog_range(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "peerDependencies": { "effect": "catalog:" }
        }
    "#},
    "@acme/web",
    "public",
    r#"packed @acme/web@1.2.3 leaked unresolved peerDependencies.effect = "catalog:"; refresh bun.lock before publishing"#
)]
#[case::private_flag(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "private": true
        }
    "#},
    "@acme/web",
    "public",
    r#"package "@acme/web" is marked private: true and cannot be published"#
)]
#[case::package_extensions(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "packageExtensions": {}
        }
    "#},
    "@acme/web",
    "public",
    r#"package "@acme/web" contains root-only packageExtensions, which must not be published"#
)]
#[case::unscoped_restricted(
    indoc! {r#"
        {
          "name": "plain-pkg",
          "version": "1.2.3"
        }
    "#},
    "plain-pkg",
    "restricted",
    r#"cannot set restricted access on unscoped package "plain-pkg""#
)]
fn inspect_packed_tarball_rejects_invalid_manifests(
    #[case] manifest: &str,
    #[case] name: &str,
    #[case] access: &str,
    #[case] expected: &str,
) {
    let suite = Suite::new("registry-npm-invalid");
    let dir = suite.scenario("case");
    let tarball = make_npm_tarball(dir.path(), "bad.tgz", &[("package.json", manifest)]);
    let err = inspect_packed_tarball(
        &tarball,
        name,
        "1.2.3",
        access,
        "https://registry.npmjs.org",
        "latest",
    )
    .unwrap_err();
    assert_eq!(format!("{err:#}"), expected, "rejection message");
}

#[test]
fn otp_challenge_detection_supports_headers_and_both_url_shapes() {
    let mut headers = HeaderMap::new();
    headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer otp"));
    assert!(is_otp_challenge(&headers, ""), "www-authenticate otp");
    assert!(
        is_otp_challenge(&HeaderMap::new(), "requires a one-time password"),
        "body fallback"
    );

    let body = indoc! {r#"
        {
          "authUrl": "https://www.npmjs.com/auth/cli/123",
          "doneUrl": "https://registry.npmjs.org/-/v1/done?authId=123"
        }
    "#};
    let urls = extract_otp_challenge(body, "http://127.0.0.1:9000").unwrap();
    assert_eq!(
        urls,
        WebAuthUrls {
            login: "https://www.npmjs.com/auth/cli/123".to_owned(),
            done: "http://127.0.0.1:9000/-/v1/done?authId=123".to_owned(),
        },
        "extracted and rewritten OTP challenge URLs"
    );
}

#[tokio::test]
async fn mock_packument_head_probe_and_version_status() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let tarball_url = format!("{uri}/@acme/web/-/@acme/web-1.0.0.tgz");

    Mock::given(method("GET"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "@acme/web",
            "versions": {
                "1.0.0": { "dist": { "tarball": tarball_url } }
            }
        })))
        .mount(&server)
        .await;

    Mock::given(method("HEAD"))
        .and(path("/@acme/web/-/@acme/web-1.0.0.tgz"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fweb/version/1.0.0/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "packageName": "@acme/web",
            "version": "1.0.0",
            "status": "published"
        })))
        .mount(&server)
        .await;

    let uri_get = uri.clone();
    let listed = spawn_blocking(move || npm_packument_lists(&uri_get, "@acme/web", "1.0.0", None))
        .await
        .expect("join packument")
        .expect("packument lists");
    assert!(listed, "packument lists 1.0.0");

    let uri_ready = uri.clone();
    let ready = spawn_blocking(move || npm_version_ready(&uri_ready, "@acme/web", "1.0.0", None))
        .await
        .expect("join head probe")
        .expect("version ready");
    assert!(ready, "packument + HEAD tarball probe ready");

    let lifecycle = spawn_blocking(move || npm_version_status(&uri, "@acme/web", "1.0.0", "tok"))
        .await
        .expect("join status")
        .expect("version status");
    assert_eq!(
        lifecycle,
        Some(NpmVersionLifecycle::Published),
        "version lifecycle"
    );
}

#[tokio::test]
async fn mock_oidc_exchange_and_direct_put_publish() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("POST"))
        .and(path("/-/npm/v1/oidc/token/exchange/package/@acme%2fweb"))
        .and(header("authorization", "Bearer gh-id-jwt"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "token_type": "oidc",
            "token": "npm_short_lived_publish_token"
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .and(header(
            "authorization",
            "Bearer npm_short_lived_publish_token",
        ))
        .and(header("npm-command", "publish"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "success": true })))
        .mount(&server)
        .await;

    let uri_oidc = uri.clone();
    let exchanged =
        spawn_blocking(move || npm_exchange_oidc_token(&uri_oidc, "@acme/web", "gh-id-jwt"))
            .await
            .expect("join oidc")
            .expect("oidc token");
    assert_eq!(
        exchanged, "npm_short_lived_publish_token",
        "exchanged token"
    );

    let suite = Suite::new("registry-npm-http");
    let dir = suite.scenario("publish-put");
    let manifest = indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.0.1"
        }
    "#};
    let tarball = make_npm_tarball(dir.path(), "web-1.0.1.tgz", &[("package.json", manifest)]);
    let packed = inspect_packed_tarball(&tarball, "@acme/web", "1.0.1", "public", &uri, "latest")
        .expect("inspect tarball");

    let outcome = spawn_blocking(move || npm_publish(&uri, &exchanged, &packed, None))
        .await
        .expect("join publish")
        .expect("publish outcome");
    assert_eq!(outcome, NpmPublishOutcome::Published, "publish outcome");
}

#[tokio::test]
async fn mock_trust_api_and_web_auth_login() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .and(header("npm-auth-type", "web"))
        .and(header("npm-command", "trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "type": "github",
                "claims": {
                    "repository": "acme/web",
                    "workflow_ref": { "file": "release.yml" }
                },
                "permissions": [GITHUB_TRUST_PUBLISH]
            }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .and(header("npm-auth-type", "web"))
        .and(header("npm-command", "trust"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/-/v1/login"))
        .and(header("npm-auth-type", "web"))
        .and(header("npm-command", "login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "loginUrl": "https://www.npmjs.com/login/cli/abc",
            "doneUrl": "https://registry.npmjs.org/-/v1/done?sessionId=abc"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "token": "npm_web_session_tok"
        })))
        .mount(&server)
        .await;

    let uri_trust = uri.clone();
    let listed = spawn_blocking(move || npm_list_trust(&uri_trust, "@acme/web", "web-token", None))
        .await
        .expect("join trust list")
        .expect("trust list");
    assert_eq!(listed.len(), 1, "one trust entry");
    assert_eq!(listed[0].repository, "acme/web", "trust repo");

    let target = GithubTrustedPublisher {
        repository: "acme/web".to_owned(),
        workflow: "release.yml".to_owned(),
        environment: None,
    };
    let uri_create = uri.clone();
    spawn_blocking(move || {
        npm_create_github_trust(&uri_create, "@acme/web", "web-token", &target, None)
    })
    .await
    .expect("join trust create")
    .expect("trust create");

    let urls = spawn_blocking(move || request_login_urls(&uri, "dev-box"))
        .await
        .expect("join login")
        .expect("login urls");
    let done = urls.done.clone();
    let web_tok = spawn_blocking(move || {
        poll_web_token(&done, Duration::from_millis(5), Duration::from_secs(2))
    })
    .await
    .expect("join poll")
    .expect("polled token");
    assert_eq!(web_tok, "npm_web_session_tok", "polled web login token");
}

#[tokio::test]
async fn mock_publish_handles_conflict_rate_limit_stage_required_and_errors() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let suite = Suite::new("registry-npm-errors");
    let dir = suite.scenario("err");
    let manifest = indoc! {r#"{"name":"@acme/err","version":"1.0.0"}"#};
    let tarball = make_npm_tarball(dir.path(), "err.tgz", &[("package.json", manifest)]);
    let packed = inspect_packed_tarball(&tarball, "@acme/err", "1.0.0", "public", &uri, "latest")
        .expect("inspect");

    Mock::given(method("PUT"))
        .and(path("/@acme%2ferr"))
        .respond_with(ResponseTemplate::new(409))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let u1 = uri.clone();
    let p1 = packed.clone();
    let conflict = spawn_blocking(move || npm_publish(&u1, "tok", &p1, Some("123456")))
        .await
        .expect("join")
        .expect("409 outcome");
    assert_eq!(
        conflict,
        NpmPublishOutcome::AlreadyPublished,
        "409 conflict"
    );

    Mock::given(method("PUT"))
        .and(path("/@acme%2ferr"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "12")
                .set_body_json(json!({ "error": "slow down" })),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let u2 = uri.clone();
    let p2 = packed.clone();
    let limited = spawn_blocking(move || npm_publish(&u2, "tok", &p2, None))
        .await
        .expect("join")
        .expect("429 outcome");
    assert!(
        matches!(
            limited,
            NpmPublishOutcome::RateLimited {
                retry_after: Some(_),
                retry_at: Some(_),
                detail: Some(_)
            }
        ),
        "expected rate limited with retry-after, got {limited:?}"
    );

    Mock::given(method("PUT"))
        .and(path("/@acme%2ferr"))
        .respond_with(ResponseTemplate::new(403).set_body_string("E_STAGE_REQUIRED"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let u3 = uri.clone();
    let p3 = packed.clone();
    let stage_err = spawn_blocking(move || npm_publish(&u3, "tok", &p3, None))
        .await
        .expect("join")
        .expect_err("403 stage required");
    assert_eq!(
        format!("{stage_err:#}"),
        format!(
            "npm publish @acme/err@1.0.0 to {uri}/@acme%2ferr refused (403 E_STAGE_REQUIRED): token or package policy requires staged publishing"
        ),
        "403 stage required message"
    );

    Mock::given(method("PUT"))
        .and(path("/@acme%2ferr"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    let uri_500 = uri.clone();
    let err = spawn_blocking(move || npm_publish(&uri_500, "tok", &packed, None))
        .await
        .expect("join")
        .expect_err("500 failure");
    assert_eq!(
        format!("{err:#}"),
        format!(
            "npm publish @acme/err@1.0.0 to {uri}/@acme%2ferr failed: 500 Internal Server Error: boom"
        ),
        "500 failure message"
    );
}

#[tokio::test]
async fn mock_check_npm_and_error_paths_cover_not_found_and_failures() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/@acme%2fmissing"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fmissing/version/1.0.0/status"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fmissing/trust"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(
            "/-/npm/v1/oidc/token/exchange/package/@acme%2fmissing",
        ))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "message": "denied" })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/v1/login"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "error": "bad login" })))
        .mount(&server)
        .await;

    let check = Check::Npm {
        registry: uri.clone(),
        name: "@acme/missing".to_owned(),
    };
    let listed =
        spawn_blocking(move || check.lists(CRATES_IO_INDEX, "1.0.0", &[("NPM_TOKEN", "tok")]))
            .await
            .expect("join check")
            .expect("404 is false");
    assert!(!listed, "404 packument returns false");

    let u1 = uri.clone();
    let status = spawn_blocking(move || npm_version_status(&u1, "@acme/missing", "1.0.0", "tok"))
        .await
        .expect("join status")
        .expect("404 status");
    assert_eq!(status, None, "404 version status");

    let u2 = uri.clone();
    let trust = spawn_blocking(move || npm_list_trust(&u2, "@acme/missing", "tok", Some("111")))
        .await
        .expect("join trust")
        .expect("404 trust");
    assert!(trust.is_empty(), "404 trust list is empty");

    let u3 = uri.clone();
    let oidc_err = spawn_blocking(move || npm_exchange_oidc_token(&u3, "@acme/missing", "jwt"))
        .await
        .expect("join oidc")
        .expect_err("401 oidc");
    assert_eq!(
        format!("{oidc_err:#}"),
        "npm OIDC token exchange for @acme/missing failed: 401 Unauthorized: denied",
        "401 oidc error"
    );

    let u4 = uri.clone();
    let login_err = spawn_blocking(move || request_login_urls(&u4, "host"))
        .await
        .expect("join login")
        .expect_err("401 login");
    assert_eq!(
        format!("{login_err:#}"),
        format!("npm web login at {uri}/-/v1/login failed: 401 Unauthorized: bad login"),
        "401 login error"
    );
}

#[tokio::test]
async fn mock_web_auth_poll_retries_202_and_times_out_cleanly() {
    let server = MockServer::start().await;
    let done_url = format!("{}/-/v1/done?sessionId=poll", server.uri());

    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(202).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "ok_tok" })))
        .mount(&server)
        .await;

    let d1 = done_url.clone();
    let tok = spawn_blocking(move || {
        poll_web_token(&d1, Duration::from_millis(5), Duration::from_secs(2))
    })
    .await
    .expect("join poll")
    .expect("polled token after 202");
    assert_eq!(tok, "ok_tok", "token after 202 retry");

    let bad = poll_web_token(
        "ftp://example.com/done",
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .expect_err("non-http doneUrl");
    insta::assert_snapshot!(
        format!("{bad:#}"),
        @r#"doneUrl must be HTTP(S): "ftp://example.com/done""#
    );

    // Timeout branch: server always answers 202 so polling expires cleanly.
    let timeout_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(202).insert_header("retry-after", "0"))
        .mount(&timeout_server)
        .await;
    let slow_done = format!("{}/-/v1/done?sessionId=slow", timeout_server.uri());
    let timed_out = spawn_blocking(move || {
        poll_web_token(
            &slow_done,
            Duration::from_millis(5),
            Duration::from_millis(20),
        )
    })
    .await
    .expect("join timeout poll")
    .expect_err("timeout error");
    insta::assert_snapshot!(
        format!("{timed_out:#}"),
        @"npm web auth timed out after 0s"
    );
}

#[test]
fn inspect_tarball_without_manifest_fails_clearly() {
    let suite = Suite::new("registry-npm-empty");
    let dir = suite.scenario("no-manifest");
    let tarball = make_npm_tarball(dir.path(), "empty.tgz", &[("README.md", "# hi\n")]);
    let err = inspect_packed_tarball(
        &tarball,
        "@acme/web",
        "1.0.0",
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .expect_err("missing package.json");
    let normalized = format!("{err:#}").replace(&tarball.display().to_string(), "<tarball>");
    insta::assert_snapshot!(normalized, @"packed tarball <tarball> contains no package/package.json");
}

#[test]
fn npm_pack_argv_covers_all_four_package_managers_and_yarn_versions() {
    use verctl_core::publisher_spec::NpmPacker;

    let suite = Suite::new("registry-npm-pack-argv");
    let berry = suite.scenario("yarn-berry");
    berry.file(".yarnrc.yml", "nodeLinker: node-modules\n");
    let classic = suite.scenario("yarn-classic");
    classic.file("yarn.lock", "# yarn lockfile v1\n");

    let staging = Path::new("/tmp/stage");
    let tar = Path::new("/tmp/stage/pkg-1.0.0.tgz");
    assert_eq!(
        super::pack::pack_argv(NpmPacker::Bun, berry.path(), staging, tar).unwrap()[..3],
        ["bun", "pm", "pack"]
    );
    assert_eq!(
        super::pack::pack_argv(NpmPacker::Pnpm, berry.path(), staging, tar).unwrap(),
        [
            "pnpm",
            "pack",
            "--pack-destination",
            "/tmp/stage",
            "--config.ignore-scripts=true",
        ]
    );
    assert_eq!(
        super::pack::pack_argv(NpmPacker::Npm, berry.path(), staging, tar).unwrap()[..4],
        ["npm", "pack", "--pack-destination", "/tmp/stage"]
    );
    assert_eq!(
        super::pack::pack_argv(NpmPacker::Yarn, berry.path(), staging, tar).unwrap(),
        ["yarn", "pack", "--out", "/tmp/stage/pkg-1.0.0.tgz"]
    );
    assert_eq!(
        super::pack::pack_argv(NpmPacker::Yarn, classic.path(), staging, tar).unwrap(),
        [
            "yarn",
            "pack",
            "--filename",
            "/tmp/stage/pkg-1.0.0.tgz",
            "--ignore-scripts",
        ]
    );
}

#[tokio::test]
async fn mock_package_visibility_returns_public_or_none() {
    use super::npm_package_is_public;

    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fweb/visibility"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "public": true })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fnew/visibility"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let u1 = uri.clone();
    assert_eq!(
        spawn_blocking(move || npm_package_is_public(&u1, "@acme/web", "tok"))
            .await
            .expect("join")
            .expect("vis"),
        Some(true)
    );
    let u2 = uri.clone();
    assert_eq!(
        spawn_blocking(move || npm_package_is_public(&u2, "@acme/new", "tok"))
            .await
            .expect("join")
            .expect("vis"),
        None
    );
}

#[tokio::test]
async fn mock_web_session_handles_otp_publish_and_trust() {
    use super::{NpmTrustEnsure, NpmWebSession};

    let server = MockServer::start().await;
    let uri = server.uri();

    // Interactive OTP flow: PUT returns 401 OTP -> poll doneUrl -> PUT with
    // npm-otp succeeds.
    let done_url = format!("{uri}/-/v1/done?otp=1");
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({
                    "authUrl": format!("{uri}/auth/otp"),
                    "doneUrl": done_url,
                })),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/v1/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "otp_999" })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .and(header("npm-otp", "otp_999"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "ok": true })))
        .mount(&server)
        .await;

    // Trust endpoints: GET returns empty, POST creates with cached OTP.
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fweb/trust"))
        .and(header("npm-otp", "otp_999"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    let suite = Suite::new("registry-npm-session");
    let dir = suite.scenario("otp-session");
    let tarball = make_npm_tarball(
        dir.path(),
        "web-1.0.0.tgz",
        &[("package.json", r#"{"name":"@acme/web","version":"1.0.0"}"#)],
    );
    let packed = inspect_packed_tarball(&tarball, "@acme/web", "1.0.0", "public", &uri, "latest")
        .expect("inspect");

    let u3 = uri.clone();
    let (pub_res, trust_res, opened) = spawn_blocking(move || {
        let mut opened_urls = Vec::new();
        let mut session = NpmWebSession::with_token(&u3, "sess_tok".to_owned(), |purpose, url| {
            opened_urls.push((purpose.to_owned(), url.to_owned()));
            Ok(())
        })
        .with_timing(Duration::from_millis(5), Duration::from_secs(2), |_| {});
        let pub_out = session.publish(&packed)?;
        let trust_out = session.ensure_github_trust(
            "@acme/web",
            &GithubTrustedPublisher {
                repository: "acme/web".to_owned(),
                workflow: "release.yml".to_owned(),
                environment: None,
            },
        )?;
        drop(session);
        Ok::<_, anyhow::Error>((pub_out, trust_out, opened_urls))
    })
    .await
    .expect("join")
    .expect("session flow");

    assert_eq!(pub_res, NpmPublishOutcome::Published);
    assert_eq!(trust_res, NpmTrustEnsure::Created);
    assert_eq!(opened.len(), 1);
    assert!(opened[0].1.ends_with("/auth/otp"));
}

#[tokio::test]
async fn mock_trust_checked_handles_otp_rate_limit_and_session_login() {
    use super::{
        NpmTrustOutcome, NpmWebSession, npm_create_github_trust, npm_create_github_trust_checked,
        npm_list_trust_checked,
    };

    let server = MockServer::start().await;
    let uri = server.uri();

    // 429 and 401 OTP paths on trust API.
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2flimit/trust"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "3"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fotp/trust"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({
                    "authUrl": format!("{uri}/otp"),
                    "doneUrl": format!("{uri}/done"),
                })),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/v1/login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "loginUrl": format!("{uri}/login"),
            "doneUrl": format!("{uri}/done"),
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "web_tok" })))
        .mount(&server)
        .await;

    let target = GithubTrustedPublisher {
        repository: "acme/repo".to_owned(),
        workflow: "release.yml".to_owned(),
        environment: None,
    };
    let u1 = uri.clone();
    let rl = spawn_blocking(move || npm_list_trust_checked(&u1, "@acme/limit", "tok", None))
        .await
        .expect("join")
        .expect("checked 429");
    assert!(matches!(rl, NpmTrustOutcome::RateLimited(Some(_))));

    let u2 = uri.clone();
    let t2 = target.clone();
    let otp =
        spawn_blocking(move || npm_create_github_trust_checked(&u2, "@acme/otp", "tok", &t2, None))
            .await
            .expect("join")
            .expect("checked 401");
    assert!(matches!(otp, NpmTrustOutcome::OtpRequired(_)));

    let u3 = uri.clone();
    let err =
        spawn_blocking(move || npm_create_github_trust(&u3, "@acme/otp", "tok", &target, None))
            .await
            .expect("join")
            .expect_err("wrapper rejects 401");
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"npm trust create for @acme/otp failed: 401 OTP required"
    );

    let u4 = uri.clone();
    let (tok, dbg) = spawn_blocking(move || {
        let session = NpmWebSession::login(&u4, "test-host", |_, _| Ok(()))?;
        let dbg = format!("{session:?}");
        Ok::<_, anyhow::Error>((session.token().to_owned(), dbg))
    })
    .await
    .expect("join")
    .expect("web login");
    assert_eq!(tok, "web_tok");
    assert_eq!(dbg.find("web_tok"), None, "Debug must redact token");
}

#[test]
fn find_packed_tarball_handles_zero_one_and_multiple_archives() {
    use verctl_core::publisher_spec::NpmPacker;

    let suite = Suite::new("registry-npm-find-tgz");
    let empty = suite.scenario("empty");
    let err0 = super::pack::find_packed_tarball(empty.path(), NpmPacker::Pnpm).unwrap_err();
    let norm0 = format!("{err0:#}").replace(&empty.path().display().to_string(), "<dir>");
    insta::assert_snapshot!(norm0, @"pnpm pack produced no .tgz archive in <dir>");

    let one = suite.scenario("one");
    one.file("pkg-1.0.0.tgz", "");
    let found = super::pack::find_packed_tarball(one.path(), NpmPacker::Pnpm).unwrap();
    assert_eq!(found, one.path().join("pkg-1.0.0.tgz"));

    let two = suite.scenario("two");
    two.file("a.tgz", "");
    two.file("b.tgz", "");
    let err2 = super::pack::find_packed_tarball(two.path(), NpmPacker::Npm).unwrap_err();
    let norm2 = format!("{err2:#}").replace(&two.path().display().to_string(), "<dir>");
    insta::assert_snapshot!(norm2, @"npm pack produced 2 .tgz archives in <dir>; expected 1");
}

#[tokio::test]
async fn mock_client_error_branches_and_head_probes() {
    let server = MockServer::start().await;
    let uri = server.uri();

    // HEAD returns 404 -> npm_version_ready is false; 503 -> Unavailable; 403
    // -> error.
    for (pkg, head_path, status) in [
        ("@acme/h404", "/t/404.tgz", 404_u16),
        ("@acme/h503", "/t/503.tgz", 503_u16),
        ("@acme/h403", "/t/403.tgz", 403_u16),
    ] {
        let escaped = escaped_package_path(pkg);
        Mock::given(method("GET"))
            .and(path(escaped))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "versions": { "1.0.0": { "dist": { "tarball": format!("{uri}{head_path}") } } }
            })))
            .mount(&server)
            .await;
        Mock::given(method("HEAD"))
            .and(path(head_path))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/@acme%2fbadtar"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": "https://user:pass@registry.example/t.tgz" } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fvis500/visibility"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({ "error": "boom" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fst500/version/1.0.0/status"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fotp-nourl"))
        .respond_with(ResponseTemplate::new(401).insert_header("www-authenticate", "OTP"))
        .mount(&server)
        .await;

    let (u1, u2, u3, u4, u5, u6, u7) = (
        uri.clone(),
        uri.clone(),
        uri.clone(),
        uri.clone(),
        uri.clone(),
        uri.clone(),
        uri.clone(),
    );
    assert!(
        !spawn_blocking(move || npm_version_ready(&u1, "@acme/h404", "1.0.0", None))
            .await
            .unwrap()
            .unwrap()
    );
    let _ = spawn_blocking(move || npm_version_ready(&u2, "@acme/h503", "1.0.0", None))
        .await
        .unwrap()
        .unwrap_err();
    let _ = spawn_blocking(move || npm_version_ready(&u3, "@acme/h403", "1.0.0", None))
        .await
        .unwrap()
        .unwrap_err();
    let _ = spawn_blocking(move || npm_version_ready(&u4, "@acme/badtar", "1.0.0", None))
        .await
        .unwrap()
        .unwrap_err();
    let _ = spawn_blocking(move || super::npm_package_is_public(&u5, "@acme/vis500", "t"))
        .await
        .unwrap()
        .unwrap_err();
    let _ = spawn_blocking(move || npm_version_status(&u6, "@acme/st500", "1.0.0", "t"))
        .await
        .unwrap()
        .unwrap_err();

    let suite = Suite::new("registry-npm-otp-nourl");
    let dir = suite.scenario("t");
    let tar = make_npm_tarball(
        dir.path(),
        "x.tgz",
        &[(
            "package.json",
            r#"{"name":"@acme/otp-nourl","version":"1.0.0","readme":"inline"}"#,
        )],
    );
    let packed =
        inspect_packed_tarball(&tar, "@acme/otp-nourl", "1.0.0", "public", &u7, "latest").unwrap();
    assert_eq!(packed.document["readme"], "inline");
    let otp_err = spawn_blocking(move || npm_publish(&u7, "t", &packed, None))
        .await
        .unwrap()
        .unwrap_err();
    insta::assert_snapshot!(
        format!("{otp_err:#}"),
        @"npm publish for @acme/otp-nourl@1.0.0 requires 2FA OTP without a browser challenge URL"
    );
}

#[test]
fn validate_packed_manifest_covers_name_version_and_mismatch_errors() {
    use serde_json::{Map, Value};

    use super::validate_packed_manifest;

    let empty = Map::new();
    let _ = validate_packed_manifest(&empty, "@acme/web", "1.0.0", "public").unwrap_err();

    let bad_name: Map<String, Value> =
        serde_json::from_str(r#"{"name":"../evil","version":"1.0.0"}"#).unwrap();
    let _ = validate_packed_manifest(&bad_name, "../evil", "1.0.0", "public").unwrap_err();

    let missing_ver: Map<String, Value> = serde_json::from_str(r#"{"name":"@acme/web"}"#).unwrap();
    let _ = validate_packed_manifest(&missing_ver, "@acme/web", "1.0.0", "public").unwrap_err();

    let wrong_ver: Map<String, Value> =
        serde_json::from_str(r#"{"name":"@acme/web","version":"2.0.0"}"#).unwrap();
    let _ = validate_packed_manifest(&wrong_ver, "@acme/web", "1.0.0", "public").unwrap_err();
}

#[tokio::test]
async fn mock_empty_error_bodies_and_fallback_token_env_coverage() {
    let server = MockServer::start().await;
    let uri = server.uri();

    for (verb, route, status) in [
        ("GET", "/@acme%2fp503", 503_u16),
        ("GET", "/@acme%2fp403", 403_u16),
        ("PUT", "/@acme%2fput500", 500_u16),
        ("GET", "/-/package/@acme%2fv500/visibility", 500_u16),
        ("GET", "/-/package/@acme%2ft429/trust", 429_u16),
        ("POST", "/-/package/@acme%2ft429/trust", 429_u16),
        ("GET", "/-/package/@acme%2ft500/trust", 500_u16),
        ("POST", "/-/package/@acme%2ft500/trust", 500_u16),
        (
            "POST",
            "/-/npm/v1/oidc/token/exchange/package/@acme%2fo500",
            500_u16,
        ),
    ] {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/@acme%2fcustom"))
        .and(header("authorization", "Bearer val"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": {} }
        })))
        .mount(&server)
        .await;

    let check = Check::Npm {
        registry: uri.clone(),
        name: "@acme/custom".to_owned(),
    };
    let listed = spawn_blocking(move || check.lists("", "1.0.0", &[("CUSTOM_TOKEN", "val")]))
        .await
        .expect("join")
        .expect("lists");
    assert!(listed);

    let suite = Suite::new("registry-npm-put500");
    let dir = suite.scenario("p");
    let tar = make_npm_tarball(
        dir.path(),
        "p.tgz",
        &[(
            "package.json",
            r#"{"name":"@acme/put500","version":"1.0.0"}"#,
        )],
    );
    let packed =
        inspect_packed_tarball(&tar, "@acme/put500", "1.0.0", "public", &uri, "latest").unwrap();
    let target = GithubTrustedPublisher {
        repository: "acme/repo".to_owned(),
        workflow: "release.yml".to_owned(),
        environment: None,
    };
    let summary = spawn_blocking(move || {
        let p503 = npm_packument_lists(&uri, "@acme/p503", "1.0.0", None).unwrap_err();
        assert!(p503.is::<Unavailable>(), "{p503:#}");
        let p403 = npm_packument_lists(&uri, "@acme/p403", "1.0.0", None).unwrap_err();
        assert!(!p403.is::<Unavailable>(), "{p403:#}");
        let errors = [
            p503,
            p403,
            npm_publish(&uri, "tok", &packed, None).unwrap_err(),
            super::npm_package_is_public(&uri, "@acme/v500", "tok").unwrap_err(),
            npm_list_trust(&uri, "@acme/t429", "tok", None).unwrap_err(),
            npm_create_github_trust(&uri, "@acme/t429", "tok", &target, None).unwrap_err(),
            npm_list_trust(&uri, "@acme/t500", "tok", None).unwrap_err(),
            npm_create_github_trust(&uri, "@acme/t500", "tok", &target, None).unwrap_err(),
            npm_exchange_oidc_token(&uri, "@acme/o500", "jwt").unwrap_err(),
            npm_oidc_audience("not a url").unwrap_err(),
        ];
        errors
            .iter()
            .map(|err| format!("{err:#}").replace(&uri, "<server>"))
            .collect::<Vec<_>>()
            .join("\n")
    })
    .await
    .expect("join");
    insta::assert_snapshot!(summary, @r#"
    GET <server>/@acme%2fp503: 503 Service Unavailable
    GET <server>/@acme%2fp403: 403 Forbidden
    npm publish @acme/put500@1.0.0 to <server>/@acme%2fput500 failed: 500 Internal Server Error
    GET <server>/-/package/@acme%2fv500/visibility: 500 Internal Server Error
    npm trust list for @acme/t429 failed: 429 Too Many Requests
    npm trust create for @acme/t429 failed: 429 Too Many Requests
    npm trust list for @acme/t500 failed: 500 Internal Server Error
    npm trust create for @acme/t500 failed: 500 Internal Server Error
    npm OIDC token exchange for @acme/o500 failed: 500 Internal Server Error
    invalid npm registry URL: "not a url": relative URL without a base
    "#);
}
