use indoc::indoc;
use rstest::rstest;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;
use verctl_test_support::{SnapshotScope, Suite};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

use super::make_npm_tarball;
use crate::{
    CRATES_IO_INDEX, Check,
    lookup::Unavailable,
    npm::{
        GithubTrustedPublisher, NpmPublishOutcome, NpmVersionLifecycle, escaped_package_path,
        inspect_packed_tarball, npm_create_github_trust, npm_exchange_oidc_token, npm_list_trust,
        npm_oidc_audience, npm_package_is_public, npm_packument_lists, npm_publish,
        npm_version_ready, npm_version_status, request_login_urls,
    },
};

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

    let (listed, ready, lifecycle) = spawn_blocking(move || {
        let listed = npm_packument_lists(&uri, "@acme/web", "1.0.0", None)?;
        let ready = npm_version_ready(&uri, "@acme/web", "1.0.0", None)?;
        let lifecycle = npm_version_status(&uri, "@acme/web", "1.0.0", "tok")?;
        Ok::<_, anyhow::Error>((listed, ready, lifecycle))
    })
    .await
    .expect("join")
    .expect("packument, head, and status");
    assert!(listed, "packument lists 1.0.0");
    assert!(ready, "packument + HEAD tarball probe ready");
    assert_eq!(lifecycle, Some(NpmVersionLifecycle::Published));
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

    let (exchanged, outcome) = spawn_blocking(move || {
        let exchanged = npm_exchange_oidc_token(&uri, "@acme/web", "gh-id-jwt")?;
        let outcome = npm_publish(&uri, &exchanged, &packed, None)?;
        Ok::<_, anyhow::Error>((exchanged, outcome))
    })
    .await
    .expect("join")
    .expect("exchange and publish");
    assert_eq!(exchanged, "npm_short_lived_publish_token");
    assert_eq!(outcome, NpmPublishOutcome::Published);
}

#[rstest]
#[case::ok_200(200, json!({ "ok": true }), NpmPublishOutcome::Published)]
#[case::created_201(201, json!({ "ok": true }), NpmPublishOutcome::Published)]
#[case::accepted_202(202, json!({ "success": true }), NpmPublishOutcome::Published)]
#[case::conflict_409(409, json!({ "error": "version exists" }), NpmPublishOutcome::AlreadyPublished)]
#[case::forbidden_403_duplicate(
    403,
    json!({ "error": "You cannot publish over the previously published versions: 0.0.1." }),
    NpmPublishOutcome::AlreadyPublished
)]
#[tokio::test]
async fn mock_publish_maps_success_and_duplicate_statuses(
    #[case] status: u16,
    #[case] body: Value,
    #[case] expected: NpmPublishOutcome,
) {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("PUT"))
        .and(path("/@acme%2fstatus"))
        .and(header("authorization", "Bearer tok"))
        .and(header("npm-command", "publish"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(&server)
        .await;

    let suite = Suite::new("registry-npm-publish-status");
    let dir = suite.scenario(&format!("status-{status}"));
    let manifest = indoc! {r#"
        {
          "name": "@acme/status",
          "version": "0.0.1"
        }
    "#};
    let tarball = make_npm_tarball(
        dir.path(),
        "status-0.0.1.tgz",
        &[("package.json", manifest)],
    );
    let packed =
        inspect_packed_tarball(&tarball, "@acme/status", "0.0.1", "public", &uri, "latest")
            .expect("inspect tarball");

    let outcome = spawn_blocking(move || npm_publish(&uri, "tok", &packed, None))
        .await
        .expect("join")
        .expect("publish outcome");
    assert_eq!(outcome, expected);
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
    Mock::given(method("PUT"))
        .and(path("/@acme%2ferr"))
        .respond_with(ResponseTemplate::new(403).set_body_string("E_STAGE_REQUIRED"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2ferr"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;

    let req_uri = uri.clone();
    let (conflict, limited, stage_err, err_500) = spawn_blocking(move || {
        let conflict = npm_publish(&req_uri, "tok", &packed, Some("123456")).expect("409 outcome");
        let limited = npm_publish(&req_uri, "tok", &packed, None).expect("429 outcome");
        let stage_err = npm_publish(&req_uri, "tok", &packed, None).expect_err("403 stage");
        let err_500 = npm_publish(&req_uri, "tok", &packed, None).expect_err("500 failure");
        (conflict, limited, stage_err, err_500)
    })
    .await
    .expect("join");

    assert_eq!(conflict, NpmPublishOutcome::AlreadyPublished);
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
    SnapshotScope::new()
        .literal(&uri, "<server>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{stage_err:#}"),
                @"npm publish @acme/err@1.0.0 to <server>/@acme%2ferr refused (403 E_STAGE_REQUIRED): token or package policy requires staged publishing"
            );
            insta::assert_snapshot!(
                format!("{err_500:#}"),
                @"npm publish @acme/err@1.0.0 to <server>/@acme%2ferr failed: 500 Internal Server Error: boom"
            );
        });
}

#[tokio::test]
async fn mock_check_npm_and_error_paths_cover_not_found_and_failures() {
    let server = MockServer::start().await;
    let uri = server.uri();

    for (verb, route, response) in [
        ("GET", "/@acme%2fmissing", ResponseTemplate::new(404)),
        (
            "GET",
            "/-/package/@acme%2fmissing/version/1.0.0/status",
            ResponseTemplate::new(404),
        ),
        (
            "GET",
            "/-/package/@acme%2fmissing/trust",
            ResponseTemplate::new(404),
        ),
        (
            "POST",
            "/-/npm/v1/oidc/token/exchange/package/@acme%2fmissing",
            ResponseTemplate::new(401).set_body_json(json!({ "message": "denied" })),
        ),
        (
            "POST",
            "/-/v1/login",
            ResponseTemplate::new(401).set_body_json(json!({ "error": "bad login" })),
        ),
    ] {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(response)
            .mount(&server)
            .await;
    }

    let req_uri = uri.clone();
    let (listed, status, trust, oidc_err, login_err) = spawn_blocking(move || {
        let check = Check::Npm {
            registry: req_uri.clone(),
            name: "@acme/missing".to_owned(),
        };
        let listed = check
            .lists(CRATES_IO_INDEX, "1.0.0", &[("NPM_TOKEN", "tok")])
            .expect("404 is false");
        let status = npm_version_status(&req_uri, "@acme/missing", "1.0.0", "tok")
            .expect("404 version status");
        let trust =
            npm_list_trust(&req_uri, "@acme/missing", "tok", Some("111")).expect("404 trust list");
        let oidc_err = npm_exchange_oidc_token(&req_uri, "@acme/missing", "jwt").expect_err("401");
        let login_err = request_login_urls(&req_uri, "host").expect_err("401 login");
        (listed, status, trust, oidc_err, login_err)
    })
    .await
    .expect("join");

    assert!(!listed);
    assert_eq!(status, None);
    assert_eq!(trust, []);
    SnapshotScope::new()
        .literal(&uri, "<server>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{oidc_err:#}"),
                @"npm OIDC token exchange for @acme/missing failed: 401 Unauthorized: denied"
            );
            insta::assert_snapshot!(
                format!("{login_err:#}"),
                @"npm web login at <server>/-/v1/login failed: 401 Unauthorized: bad login"
            );
        });
}

#[tokio::test]
async fn mock_package_visibility_returns_public_or_none() {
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

    let (existing, missing) = spawn_blocking(move || {
        let existing = npm_package_is_public(&uri, "@acme/web", "tok")?;
        let missing = npm_package_is_public(&uri, "@acme/new", "tok")?;
        Ok::<_, anyhow::Error>((existing, missing))
    })
    .await
    .expect("join")
    .expect("visibility queries");
    assert_eq!(existing, Some(true));
    assert_eq!(missing, None);
}

#[derive(Clone, Copy)]
enum AvailabilityExpectation {
    Unavailable,
    Fatal,
    Any,
}

impl AvailabilityExpectation {
    fn verify(self, err: &anyhow::Error) {
        match self {
            Self::Unavailable => assert!(err.is::<Unavailable>(), "expected Unavailable: {err:#}"),
            Self::Fatal => assert!(!err.is::<Unavailable>(), "expected fatal error: {err:#}"),
            Self::Any => {}
        }
    }
}

async fn mount_head_tarball_mock(
    server: &MockServer,
    uri: &str,
    pkg: &str,
    head_path: &str,
    status: u16,
) {
    Mock::given(method("GET"))
        .and(path(escaped_package_path(pkg)))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": format!("{uri}{head_path}") } } }
        })))
        .mount(server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(head_path))
        .respond_with(ResponseTemplate::new(status))
        .mount(server)
        .await;
}

#[tokio::test]
async fn mock_head_404_reports_version_not_ready() {
    let server = MockServer::start().await;
    let uri = server.uri();
    mount_head_tarball_mock(&server, &uri, "@acme/h404", "/t/404.tgz", 404).await;
    let ready = spawn_blocking(move || npm_version_ready(&uri, "@acme/h404", "1.0.0", None))
        .await
        .expect("join")
        .expect("404 HEAD returns Ok(false)");
    assert!(!ready);
}

#[derive(Clone, Copy)]
enum ClientErrorBranch {
    Head503,
    Head403,
    TarballWithCredentials,
    Visibility500,
    VersionStatus500,
    PublishOtpWithoutUrl,
}

#[rstest]
#[case::head_503(
    ClientErrorBranch::Head503,
    AvailabilityExpectation::Unavailable,
    "HEAD <server>/t/503.tgz: 503 Service Unavailable"
)]
#[case::head_403(
    ClientErrorBranch::Head403,
    AvailabilityExpectation::Fatal,
    "HEAD <server>/t/403.tgz: 403 Forbidden"
)]
#[case::tarball_credentials(
    ClientErrorBranch::TarballWithCredentials,
    AvailabilityExpectation::Any,
    r#"dist.tarball must be an HTTP(S) URL without embedded credentials: "https://user:pass@registry.example/t.tgz""#
)]
#[case::visibility_500(
    ClientErrorBranch::Visibility500,
    AvailabilityExpectation::Any,
    "GET <server>/-/package/@acme%2fvis500/visibility: 500 Internal Server Error: boom"
)]
#[case::version_status_500(
    ClientErrorBranch::VersionStatus500,
    AvailabilityExpectation::Any,
    "GET <server>/-/package/@acme%2fst500/version/1.0.0/status: 500 Internal Server Error"
)]
#[case::publish_otp_without_url(
    ClientErrorBranch::PublishOtpWithoutUrl,
    AvailabilityExpectation::Any,
    "npm publish for @acme/otp-nourl@1.0.0 requires 2FA OTP without a browser challenge URL"
)]
#[tokio::test]
async fn mock_client_error_branches(
    #[case] branch: ClientErrorBranch,
    #[case] availability: AvailabilityExpectation,
    #[case] expected: &str,
) {
    let server = MockServer::start().await;
    let uri = server.uri();

    let packed = match branch {
        ClientErrorBranch::Head503 => {
            mount_head_tarball_mock(&server, &uri, "@acme/h503", "/t/503.tgz", 503).await;
            None
        }
        ClientErrorBranch::Head403 => {
            mount_head_tarball_mock(&server, &uri, "@acme/h403", "/t/403.tgz", 403).await;
            None
        }
        ClientErrorBranch::TarballWithCredentials => {
            Mock::given(method("GET"))
                .and(path("/@acme%2fbadtar"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "versions": { "1.0.0": { "dist": { "tarball": "https://user:pass@registry.example/t.tgz" } } }
                })))
                .mount(&server)
                .await;
            None
        }
        ClientErrorBranch::Visibility500 => {
            Mock::given(method("GET"))
                .and(path("/-/package/@acme%2fvis500/visibility"))
                .respond_with(ResponseTemplate::new(500).set_body_json(json!({ "error": "boom" })))
                .mount(&server)
                .await;
            None
        }
        ClientErrorBranch::VersionStatus500 => {
            Mock::given(method("GET"))
                .and(path("/-/package/@acme%2fst500/version/1.0.0/status"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&server)
                .await;
            None
        }
        ClientErrorBranch::PublishOtpWithoutUrl => {
            Mock::given(method("PUT"))
                .and(path("/@acme%2fotp-nourl"))
                .respond_with(ResponseTemplate::new(401).insert_header("www-authenticate", "OTP"))
                .mount(&server)
                .await;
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
                inspect_packed_tarball(&tar, "@acme/otp-nourl", "1.0.0", "public", &uri, "latest")
                    .unwrap();
            assert_eq!(packed.document["readme"], "inline");
            Some(packed)
        }
    };

    let req_uri = uri.clone();
    let err = spawn_blocking(move || match branch {
        ClientErrorBranch::Head503 => {
            npm_version_ready(&req_uri, "@acme/h503", "1.0.0", None).unwrap_err()
        }
        ClientErrorBranch::Head403 => {
            npm_version_ready(&req_uri, "@acme/h403", "1.0.0", None).unwrap_err()
        }
        ClientErrorBranch::TarballWithCredentials => {
            npm_version_ready(&req_uri, "@acme/badtar", "1.0.0", None).unwrap_err()
        }
        ClientErrorBranch::Visibility500 => {
            npm_package_is_public(&req_uri, "@acme/vis500", "t").unwrap_err()
        }
        ClientErrorBranch::VersionStatus500 => {
            npm_version_status(&req_uri, "@acme/st500", "1.0.0", "t").unwrap_err()
        }
        ClientErrorBranch::PublishOtpWithoutUrl => {
            npm_publish(&req_uri, "t", packed.as_ref().expect("packed"), None).unwrap_err()
        }
    })
    .await
    .expect("join");

    availability.verify(&err);
    let rendered = format!("{err:#}").replace(&uri, "<server>");
    assert_eq!(rendered, expected);
}

#[tokio::test]
async fn npm_check_sends_only_known_token_env_vars() {
    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/@acme%2fcustom"))
        .and(header("authorization", "Bearer val"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": {} }
        })))
        .mount(&server)
        .await;

    let req_uri = uri.clone();
    spawn_blocking(move || {
        let check = Check::Npm {
            registry: req_uri,
            name: "@acme/custom".to_owned(),
        };
        assert!(
            !check
                .lists("", "1.0.0", &[("CUSTOM_TOKEN", "val")])
                .expect("unrelated env var is not sent as npm token")
        );
        assert!(
            check
                .lists("", "1.0.0", &[("NODE_AUTH_TOKEN", "val")])
                .expect("known npm token env var authenticates")
        );
        assert!(
            check
                .lists_with_token("", "1.0.0", &[("CUSTOM_TOKEN", "other")], Some("val"))
                .expect("explicit token overrides unrelated env vars")
        );
    })
    .await
    .expect("join");
}

#[derive(Clone, Copy)]
enum EmptyBodyOp {
    Packument(&'static str),
    Publish,
    Visibility,
    TrustList(&'static str),
    TrustCreate(&'static str),
    OidcExchange,
}

#[rstest]
#[case::packument_503(
    "GET",
    "/@acme%2fp503",
    503,
    EmptyBodyOp::Packument("@acme/p503"),
    AvailabilityExpectation::Unavailable,
    "GET <server>/@acme%2fp503: 503 Service Unavailable"
)]
#[case::packument_403(
    "GET",
    "/@acme%2fp403",
    403,
    EmptyBodyOp::Packument("@acme/p403"),
    AvailabilityExpectation::Fatal,
    "GET <server>/@acme%2fp403: 403 Forbidden"
)]
#[case::publish_500(
    "PUT",
    "/@acme%2fput500",
    500,
    EmptyBodyOp::Publish,
    AvailabilityExpectation::Any,
    "npm publish @acme/put500@1.0.0 to <server>/@acme%2fput500 failed: 500 Internal Server Error"
)]
#[case::visibility_500(
    "GET",
    "/-/package/@acme%2fv500/visibility",
    500,
    EmptyBodyOp::Visibility,
    AvailabilityExpectation::Any,
    "GET <server>/-/package/@acme%2fv500/visibility: 500 Internal Server Error"
)]
#[case::trust_list_429(
    "GET",
    "/-/package/@acme%2ft429/trust",
    429,
    EmptyBodyOp::TrustList("@acme/t429"),
    AvailabilityExpectation::Any,
    "npm trust list for @acme/t429 failed: 429 Too Many Requests"
)]
#[case::trust_create_429(
    "POST",
    "/-/package/@acme%2ft429/trust",
    429,
    EmptyBodyOp::TrustCreate("@acme/t429"),
    AvailabilityExpectation::Any,
    "npm trust create for @acme/t429 failed: 429 Too Many Requests"
)]
#[case::trust_list_500(
    "GET",
    "/-/package/@acme%2ft500/trust",
    500,
    EmptyBodyOp::TrustList("@acme/t500"),
    AvailabilityExpectation::Any,
    "npm trust list for @acme/t500 failed: 500 Internal Server Error"
)]
#[case::trust_create_500(
    "POST",
    "/-/package/@acme%2ft500/trust",
    500,
    EmptyBodyOp::TrustCreate("@acme/t500"),
    AvailabilityExpectation::Any,
    "npm trust create for @acme/t500 failed: 500 Internal Server Error"
)]
#[case::oidc_exchange_500(
    "POST",
    "/-/npm/v1/oidc/token/exchange/package/@acme%2fo500",
    500,
    EmptyBodyOp::OidcExchange,
    AvailabilityExpectation::Any,
    "npm OIDC token exchange for @acme/o500 failed: 500 Internal Server Error"
)]
#[tokio::test]
async fn mock_empty_error_bodies(
    #[case] verb: &'static str,
    #[case] route: &'static str,
    #[case] status: u16,
    #[case] op: EmptyBodyOp,
    #[case] availability: AvailabilityExpectation,
    #[case] expected: &str,
) {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method(verb))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status))
        .mount(&server)
        .await;

    let packed = matches!(op, EmptyBodyOp::Publish).then(|| {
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
        inspect_packed_tarball(&tar, "@acme/put500", "1.0.0", "public", &uri, "latest").unwrap()
    });
    let target = GithubTrustedPublisher {
        repository: "acme/repo".to_owned(),
        workflow: "release.yml".to_owned(),
        environment: None,
    };

    let req_uri = uri.clone();
    let err = spawn_blocking(move || match op {
        EmptyBodyOp::Packument(pkg) => {
            npm_packument_lists(&req_uri, pkg, "1.0.0", None).unwrap_err()
        }
        EmptyBodyOp::Publish => {
            npm_publish(&req_uri, "tok", packed.as_ref().expect("packed"), None).unwrap_err()
        }
        EmptyBodyOp::Visibility => {
            npm_package_is_public(&req_uri, "@acme/v500", "tok").unwrap_err()
        }
        EmptyBodyOp::TrustList(pkg) => npm_list_trust(&req_uri, pkg, "tok", None).unwrap_err(),
        EmptyBodyOp::TrustCreate(pkg) => {
            npm_create_github_trust(&req_uri, pkg, "tok", &target, None).unwrap_err()
        }
        EmptyBodyOp::OidcExchange => {
            npm_exchange_oidc_token(&req_uri, "@acme/o500", "jwt").unwrap_err()
        }
    })
    .await
    .expect("join");

    availability.verify(&err);
    let rendered = format!("{err:#}").replace(&uri, "<server>");
    assert_eq!(rendered, expected);
}

#[test]
fn invalid_npm_oidc_audience_url_is_rejected() {
    let err = npm_oidc_audience("not a url").unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        r#"invalid npm registry URL: "not a url": relative URL without a base"#
    );
}
