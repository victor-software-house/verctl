use rstest::rstest;
use serde_json::json;
use tokio::task::spawn_blocking;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

use crate::{
    Check,
    lookup::Unavailable,
    npm::{GITHUB_PACKAGES_REGISTRY, NPM_REGISTRY, is_github_packages_registry, npm_version_ready},
    npm_token_from_env,
};

#[derive(Clone, Copy)]
enum ProbeFailure {
    Unavailable,
    Fatal,
}

impl ProbeFailure {
    fn verify(self, err: &anyhow::Error) {
        match self {
            Self::Unavailable => assert!(err.is::<Unavailable>(), "expected Unavailable: {err:#}"),
            Self::Fatal => assert!(!err.is::<Unavailable>(), "expected fatal error: {err:#}"),
        }
    }
}

#[rstest]
#[case::exact(GITHUB_PACKAGES_REGISTRY, true)]
#[case::trailing_slash("https://npm.pkg.github.com/", true)]
#[case::org_path("https://npm.pkg.github.com/acme", true)]
#[case::explicit_default_port("https://npm.pkg.github.com:443", true)]
#[case::uppercase_host("https://NPM.PKG.GITHUB.COM/", true)]
#[case::http_scheme("http://npm.pkg.github.com", false)]
#[case::non_default_port("https://npm.pkg.github.com:8443", false)]
#[case::npmjs(NPM_REGISTRY, false)]
#[case::suffix_spoof("https://npm.pkg.github.com.evil.example", false)]
#[case::prefix_spoof("https://evil.npm.pkg.github.com", false)]
#[case::path_spoof("https://evil.example/npm.pkg.github.com", false)]
#[case::embedded_credentials("https://user:pass@npm.pkg.github.com", false)]
#[case::embedded_user("https://user@npm.pkg.github.com", false)]
#[case::invalid_url("not a url", false)]
#[case::empty("", false)]
fn is_github_packages_registry_matches_exact_origin(
    #[case] registry: &str,
    #[case] expected: bool,
) {
    assert_eq!(is_github_packages_registry(registry), expected);
}

#[rstest]
#[case::head_405_get_206(405, 206, true)]
#[case::head_405_get_200(405, 200, true)]
#[case::head_405_get_404(405, 404, false)]
#[case::head_501_get_206(501, 206, true)]
#[tokio::test]
async fn mock_head_fallback_to_ranged_get_classifies_statuses(
    #[case] head_status: u16,
    #[case] get_status: u16,
    #[case] expected: bool,
) {
    let server = MockServer::start().await;
    let uri = server.uri();
    let tarball_path = "/download/@acme/pkg/1.0.0/pkg.tgz";

    Mock::given(method("GET"))
        .and(path("/@acme%2fpkg"))
        .and(header("authorization", "Bearer gh-tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": format!("{uri}{tarball_path}") } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(tarball_path))
        .and(header("cache-control", "no-cache"))
        .and(header("authorization", "Bearer gh-tok"))
        .respond_with(ResponseTemplate::new(head_status))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(tarball_path))
        .and(header("range", "bytes=0-0"))
        .and(header("cache-control", "no-cache"))
        .and(header("authorization", "Bearer gh-tok"))
        .respond_with(ResponseTemplate::new(get_status).set_body_bytes(b"x".as_slice()))
        .expect(1)
        .mount(&server)
        .await;

    let ready =
        spawn_blocking(move || npm_version_ready(&uri, "@acme/pkg", "1.0.0", Some("gh-tok")))
            .await
            .expect("join")
            .expect("ranged GET fallback result");
    assert_eq!(ready, expected);
}

#[rstest]
#[case::head_405_get_503(
    405,
    503,
    ProbeFailure::Unavailable,
    "GET <server>/download/fb.tgz: 503 Service Unavailable"
)]
#[case::head_501_get_503(
    501,
    503,
    ProbeFailure::Unavailable,
    "GET <server>/download/fb.tgz: 503 Service Unavailable"
)]
#[case::head_405_get_403(
    405,
    403,
    ProbeFailure::Fatal,
    "GET <server>/download/fb.tgz: 403 Forbidden"
)]
#[tokio::test]
async fn mock_head_fallback_get_error_branches(
    #[case] head_status: u16,
    #[case] get_status: u16,
    #[case] failure: ProbeFailure,
    #[case] expected: &str,
) {
    let server = MockServer::start().await;
    let uri = server.uri();
    let tarball_path = "/download/fb.tgz";

    Mock::given(method("GET"))
        .and(path("/@acme%2ffb"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": format!("{uri}{tarball_path}") } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(tarball_path))
        .respond_with(ResponseTemplate::new(head_status))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(tarball_path))
        .and(header("range", "bytes=0-0"))
        .respond_with(ResponseTemplate::new(get_status))
        .expect(1)
        .mount(&server)
        .await;

    let req_uri = uri.clone();
    let err = spawn_blocking(move || npm_version_ready(&req_uri, "@acme/fb", "1.0.0", None))
        .await
        .expect("join")
        .unwrap_err();
    failure.verify(&err);
    assert_eq!(format!("{err:#}").replace(&uri, "<server>"), expected);
}

#[tokio::test]
async fn mock_tarball_fallback_strips_auth_on_cross_origin_tarball() {
    let registry_server = MockServer::start().await;
    let cdn_server = MockServer::start().await;
    let registry_uri = registry_server.uri();
    let tarball_url = format!("{}/tarballs/pkg-1.0.0.tgz", cdn_server.uri());

    Mock::given(method("GET"))
        .and(path("/@acme%2fcdn"))
        .and(header("authorization", "Bearer secret-tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": tarball_url } } }
        })))
        .expect(1)
        .mount(&registry_server)
        .await;
    Mock::given(method("HEAD"))
        .and(path("/tarballs/pkg-1.0.0.tgz"))
        .respond_with(ResponseTemplate::new(405))
        .expect(1)
        .mount(&cdn_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/tarballs/pkg-1.0.0.tgz"))
        .and(header("range", "bytes=0-0"))
        .and(header("cache-control", "no-cache"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(b"z".as_slice()))
        .expect(1)
        .mount(&cdn_server)
        .await;

    let ready = spawn_blocking(move || {
        npm_version_ready(&registry_uri, "@acme/cdn", "1.0.0", Some("secret-tok"))
    })
    .await
    .expect("join")
    .expect("cross-origin fallback succeeds");
    assert!(ready);

    let cdn_requests = cdn_server
        .received_requests()
        .await
        .expect("recorded cdn requests");
    assert_eq!(cdn_requests.len(), 2);
    for request in &cdn_requests {
        assert!(
            !request.headers.contains_key("authorization"),
            "cross-origin {} probe must not carry authorization",
            request.method
        );
    }
}

#[rstest]
#[case::gh_packages_uses_github_token(
    GITHUB_PACKAGES_REGISTRY,
    &[("GITHUB_TOKEN", "gh_tok")],
    Some("gh_tok")
)]
#[case::gh_packages_prefers_npm_token_over_github_token(
    "https://npm.pkg.github.com/",
    &[("GITHUB_TOKEN", "gh_tok"), ("NPM_TOKEN", "npm_tok")],
    Some("npm_tok")
)]
#[case::gh_packages_skips_empty_npm_token(
    GITHUB_PACKAGES_REGISTRY,
    &[("NPM_TOKEN", ""), ("GITHUB_TOKEN", "gh_tok")],
    Some("gh_tok")
)]
#[case::npmjs_ignores_github_token(
    NPM_REGISTRY,
    &[("GITHUB_TOKEN", "gh_tok")],
    None
)]
#[case::http_gh_packages_ignores_github_token(
    "http://npm.pkg.github.com",
    &[("GITHUB_TOKEN", "gh_tok")],
    None
)]
#[case::custom_port_ignores_github_token(
    "https://npm.pkg.github.com:8443",
    &[("GITHUB_TOKEN", "gh_tok")],
    None
)]
#[case::spoofed_host_ignores_github_token(
    "https://npm.pkg.github.com.evil.example",
    &[("GITHUB_TOKEN", "gh_tok")],
    None
)]
fn npm_token_from_env_scopes_github_token_to_github_packages(
    #[case] registry: &str,
    #[case] env: &[(&str, &str)],
    #[case] expected: Option<&str>,
) {
    assert_eq!(npm_token_from_env(registry, env), expected);
}

#[rstest]
#[case::gh_packages_fallback(
    Check::Npm {
        registry: GITHUB_PACKAGES_REGISTRY.to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    Some("gh_tok")
)]
#[case::gh_packages_explicit_wins(
    Check::Npm {
        registry: "https://npm.pkg.github.com/".to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    Some("reg_tok"),
    Some("gh_tok"),
    Some("reg_tok")
)]
#[case::gh_packages_empty_explicit_falls_back(
    Check::Npm {
        registry: GITHUB_PACKAGES_REGISTRY.to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    Some(""),
    Some("gh_tok"),
    Some("gh_tok")
)]
#[case::gh_packages_empty_github_token_is_none(
    Check::Npm {
        registry: GITHUB_PACKAGES_REGISTRY.to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some(""),
    None
)]
#[case::npmjs_never_gets_github_token(
    Check::Npm {
        registry: NPM_REGISTRY.to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    None
)]
#[case::spoofed_registry_never_gets_github_token(
    Check::Npm {
        registry: "https://npm.pkg.github.com.evil.example".to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    None
)]
#[case::crates_io_never_gets_github_token(
    Check::CratesIo {
        name: "acme".to_owned(),
    },
    None,
    Some("gh_tok"),
    None
)]
#[case::unchecked_never_gets_github_token(Check::Unchecked, None, Some("gh_tok"), None)]
fn check_bearer_token_scopes_github_token_to_github_packages(
    #[case] check: Check,
    #[case] registry_token: Option<&str>,
    #[case] github_token: Option<&str>,
    #[case] expected: Option<&str>,
) {
    assert_eq!(check.bearer_token(registry_token, github_token), expected);
}

#[tokio::test]
async fn npm_check_does_not_send_github_token_to_non_github_registry() {
    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/@acme%2fthird-party"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let listed = spawn_blocking(move || {
        let check = Check::Npm {
            registry: uri,
            name: "@acme/third-party".to_owned(),
        };
        check.lists("", "1.0.0", &[("GITHUB_TOKEN", "gh_secret")])
    })
    .await
    .expect("join")
    .expect("404 is unlisted");
    assert!(!listed);

    let requests = server.received_requests().await.expect("recorded requests");
    assert_eq!(requests.len(), 1);
    assert!(
        !requests[0].headers.contains_key("authorization"),
        "GITHUB_TOKEN must never be sent to non-GitHub npm registries"
    );
}
