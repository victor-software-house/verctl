use std::collections::BTreeMap;
use std::env;
use std::fs::File;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use flate2::Compression;
use flate2::write::GzEncoder;
use indoc::formatdoc;
use rstest::rstest;
use serde_json::json;
use tar::{Builder, Header};
use tokio::task::spawn_blocking;
use verctl_registry::Check;
use verctl_registry::npm::{
    PackedNpmPackage, SIGSTORE_BUNDLE_V03_MEDIA_TYPE, inspect_packed_tarball,
};
use verctl_test_support::{SnapshotScope, Suite};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::publish::burst::RateLimited;
use crate::publish::npm_auth::{
    ResolvedNpmAuth, maybe_attach_npm_provenance_with, resolve_npm_token, resolve_npm_token_with,
    should_attach_provenance,
};
use crate::publish::upload::upload_packed_npm;
use crate::publisher::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmUpload, Upload};

#[test]
fn resolve_npm_token_handles_explicit_token_and_missing_credentials() {
    let auto = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access: NpmAccess::Public,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Auto,
        dist_tag: "latest".into(),
    };
    let explicit =
        resolve_npm_token(&auto, "@acme/pkg", Some(("NPM_TOKEN", "t"))).expect("explicit token");
    assert_eq!(explicit.token, "t");
    assert!(!explicit.used_oidc);

    let token_mode = NpmUpload {
        auth: NpmAuth::Token,
        ..auto.clone()
    };
    let explicit_tok = resolve_npm_token(&token_mode, "@acme/pkg", Some(("NPM_TOKEN", "s")))
        .expect("token mode explicit");
    assert_eq!(explicit_tok.token, "s");
    assert!(!explicit_tok.used_oidc);

    let missing_tok =
        resolve_npm_token(&token_mode, "@acme/pkg", None).expect_err("token mode without token");
    assert_eq!(
        format!("{missing_tok:#}"),
        "npm token publish for @acme/pkg needs VERCTL_REGISTRY_TOKEN (or GITHUB_TOKEN for npm.pkg.github.com)"
    );

    let oidc_mode = NpmUpload {
        auth: NpmAuth::Oidc,
        ..auto
    };
    if env::var_os("ACTIONS_ID_TOKEN_REQUEST_URL").is_none() {
        let missing_oidc =
            resolve_npm_token(&oidc_mode, "@acme/pkg", None).expect_err("oidc without env");
        assert_eq!(
            format!("{missing_oidc:#}"),
            "npm OIDC publish for @acme/pkg needs ACTIONS_ID_TOKEN_REQUEST_URL and ACTIONS_ID_TOKEN_REQUEST_TOKEN (grant id-token: write on GitHub Actions)"
        );
    }
}

fn make_test_packed_npm() -> PackedNpmPackage {
    let suite = Suite::new("publish-npm-provenance");
    let dir = suite.scenario("tgz");
    let tar_path = dir.path().join("pkg.tgz");
    let file = File::create(&tar_path).expect("tar");
    let mut builder = Builder::new(GzEncoder::new(file, Compression::default()));
    let body = br#"{"name":"@acme/web","version":"1.0.0"}"#;
    let mut header = Header::new_gnu();
    header.set_size(u64::try_from(body.len()).expect("len"));
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "package/package.json", &body[..])
        .expect("append");
    builder.into_inner().expect("gz").finish().expect("finish");
    inspect_packed_tarball(
        &tar_path,
        "@acme/web",
        "1.0.0",
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .expect("inspect")
}

async fn mount_sigstore_test_mocks(server: &MockServer) {
    let leaf_b64 = STANDARD.encode(b"leaf-cert-der");
    let leaf_pem = formatdoc! {"
        -----BEGIN CERTIFICATE-----
        {leaf_b64}
        -----END CERTIFICATE-----
    "};
    Mock::given(method("POST"))
        .and(path("/api/v2/signingCert"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "signedCertificateEmbeddedSct": { "chain": { "certificates": [leaf_pem] } }
        })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/log/entries"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uuid": {
                "body": STANDARD.encode(b"body"),
                "integratedTime": 1_733_400_000_i64,
                "logID": "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                "logIndex": 7_i64
            }
        })))
        .mount(server)
        .await;
}

#[test]
fn resolve_npm_token_with_covers_github_packages_and_auto_oidc() {
    let gh_pkg = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://npm.pkg.github.com".into(),
        access: NpmAccess::Restricted,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Auto,
        dist_tag: "latest".into(),
    };
    let gh_tok = resolve_npm_token_with(
        &gh_pkg,
        "@acme/web",
        None,
        |k| (k == "GITHUB_TOKEN").then(|| "ghp_tok".into()),
        |_, _| panic!("OIDC exchange should not run for GITHUB_TOKEN"),
    )
    .expect("gh packages auto uses GITHUB_TOKEN");
    assert_eq!(gh_tok.token, "ghp_tok");
    let gh_tok_mode = NpmUpload {
        auth: NpmAuth::Token,
        ..gh_pkg.clone()
    };
    assert_eq!(
        resolve_npm_token_with(
            &gh_tok_mode,
            "@acme/web",
            None,
            |k| (k == "GITHUB_TOKEN").then(|| "ghp_tok".into()),
            |_, _| panic!("OIDC exchange should not run in token mode"),
        )
        .expect("token mode uses GITHUB_TOKEN")
        .token,
        "ghp_tok"
    );
    let err = resolve_npm_token_with(
        &gh_pkg,
        "@acme/web",
        None,
        |_| None,
        |_, _| panic!("OIDC exchange should not run without OIDC credentials"),
    )
    .expect_err("auto without creds fails");
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"npm publish for @acme/web to https://npm.pkg.github.com needs id-token: write (OIDC) or VERCTL_REGISTRY_TOKEN"
    );

    let base_npm = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access: NpmAccess::Public,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Never,
        dist_tag: "latest".into(),
    };
    let oidc_auto = resolve_npm_token_with(
        &base_npm,
        "@acme/web",
        None,
        |k| {
            matches!(
                k,
                "ACTIONS_ID_TOKEN_REQUEST_URL" | "ACTIONS_ID_TOKEN_REQUEST_TOKEN"
            )
            .then(|| "x".into())
        },
        |_, _| {
            Ok(ResolvedNpmAuth {
                token: "oidc_tok".into(),
                used_oidc: true,
            })
        },
    )
    .expect("auto oidc");
    assert!(oidc_auto.used_oidc);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteVisibility {
    Public,
    Private,
    Unpublished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SigningDecision {
    Sign,
    Skip,
}

#[rstest]
#[case::never_skips(
    NpmProvenance::Never,
    NpmAccess::Public,
    Some("public"),
    RemoteVisibility::Public,
    SigningDecision::Skip
)]
#[case::always_signs(
    NpmProvenance::Always,
    NpmAccess::Restricted,
    Some("private"),
    RemoteVisibility::Private,
    SigningDecision::Sign
)]
#[case::auto_public_repo_and_package_signs(
    NpmProvenance::Auto,
    NpmAccess::Restricted,
    Some("PUBLIC"),
    RemoteVisibility::Public,
    SigningDecision::Sign
)]
#[case::auto_private_package_skips(
    NpmProvenance::Auto,
    NpmAccess::Public,
    Some("public"),
    RemoteVisibility::Private,
    SigningDecision::Skip
)]
#[case::auto_unpublished_falls_back_to_public_access(
    NpmProvenance::Auto,
    NpmAccess::Public,
    Some("public"),
    RemoteVisibility::Unpublished,
    SigningDecision::Sign
)]
#[case::auto_unpublished_falls_back_to_restricted_access(
    NpmProvenance::Auto,
    NpmAccess::Restricted,
    Some("public"),
    RemoteVisibility::Unpublished,
    SigningDecision::Skip
)]
#[case::auto_private_repo_skips_registry_check(
    NpmProvenance::Auto,
    NpmAccess::Public,
    Some("private"),
    RemoteVisibility::Public,
    SigningDecision::Skip
)]
fn should_attach_provenance_follows_policy_and_visibility(
    #[case] provenance: NpmProvenance,
    #[case] access: NpmAccess,
    #[case] repo_visibility: Option<&str>,
    #[case] remote: RemoteVisibility,
    #[case] expected: SigningDecision,
) {
    let npm = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access,
        auth: NpmAuth::Auto,
        provenance,
        dist_tag: "latest".into(),
    };
    let auth = ResolvedNpmAuth {
        token: "oidc_tok".into(),
        used_oidc: true,
    };
    let remote_flag = match remote {
        RemoteVisibility::Public => Some(true),
        RemoteVisibility::Private => Some(false),
        RemoteVisibility::Unpublished => None,
    };
    let actual = should_attach_provenance(
        &npm,
        &auth,
        "@acme/web",
        &|key| {
            (key == "GITHUB_REPOSITORY_VISIBILITY")
                .then_some(repo_visibility)
                .flatten()
                .map(str::to_owned)
        },
        |_, _, _| Ok(remote_flag),
    )
    .expect("provenance decision");
    assert_eq!(actual, expected == SigningDecision::Sign);
}

#[tokio::test]
async fn maybe_attach_npm_provenance_with_covers_policy_and_sigstore_signing() {
    let server = MockServer::start().await;
    let uri = server.uri();
    mount_sigstore_test_mocks(&server).await;

    let mut packed = make_test_packed_npm();
    let base_npm = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access: NpmAccess::Public,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Never,
        dist_tag: "latest".into(),
    };
    let oidc_auto = ResolvedNpmAuth {
        token: "oidc_tok".into(),
        used_oidc: true,
    };

    maybe_attach_npm_provenance_with(
        &base_npm,
        &oidc_auto,
        &mut packed,
        &uri,
        &uri,
        |_| None,
        |_, _| Ok(String::new()),
    )
    .expect("never skips");
    assert!(
        packed.document["_attachments"]
            .get("@acme/web-1.0.0.sigstore")
            .is_none()
    );

    let auto_npm = NpmUpload {
        provenance: NpmProvenance::Auto,
        ..base_npm.clone()
    };
    maybe_attach_npm_provenance_with(
        &auto_npm,
        &oidc_auto,
        &mut packed,
        &uri,
        &uri,
        |_| None,
        |_, _| Ok(String::new()),
    )
    .expect("auto skips when repo not public");

    let always_npm = NpmUpload {
        provenance: NpmProvenance::Always,
        ..base_npm
    };
    let env_map = BTreeMap::from([
        ("GITHUB_REPOSITORY", "acme/web"),
        ("GITHUB_REPOSITORY_ID", "1"),
        ("GITHUB_REPOSITORY_OWNER_ID", "2"),
        ("GITHUB_SHA", "deadbeef"),
        ("GITHUB_REF", "refs/heads/main"),
        (
            "GITHUB_WORKFLOW_REF",
            "acme/web/.github/workflows/release.yml@refs/heads/main",
        ),
        ("GITHUB_RUN_ID", "9"),
        ("GITHUB_EVENT_NAME", "push"),
    ]);
    let jwt = format!(
        "h.{}.s",
        URL_SAFE_NO_PAD.encode(r#"{"sub":"repo:acme/web:ref:refs/heads/main"}"#)
    );
    let signed = spawn_blocking(move || {
        maybe_attach_npm_provenance_with(
            &always_npm,
            &oidc_auto,
            &mut packed,
            &uri,
            &uri,
            |k| env_map.get(k).map(|v| (*v).to_owned()),
            |_, _| Ok(jwt.clone()),
        )?;
        Ok::<_, anyhow::Error>(packed)
    })
    .await
    .expect("join")
    .expect("signed provenance");
    assert_eq!(
        signed.document["_attachments"]["@acme/web-1.0.0.sigstore"]["content_type"],
        SIGSTORE_BUNDLE_V03_MEDIA_TYPE
    );
}

async fn mount_upload_npm_mocks(server: &MockServer, uri: &str) {
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(201))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(409))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "9"))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({
                    "authUrl": format!("{uri}/otp"),
                    "doneUrl": format!("{uri}/done"),
                })),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": {} }
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn upload_packed_npm_covers_published_already_rate_limit_and_otp() {
    let server = MockServer::start().await;
    let uri = server.uri();
    mount_upload_npm_mocks(&server, &uri).await;

    let packed = make_test_packed_npm();
    let upload = Upload {
        name: "@acme/web".into(),
        version: "1.0.0".into(),
        manifest: PathBuf::from("package.json"),
        argv: Vec::new(),
        check: Check::Npm {
            registry: uri.clone(),
            name: "@acme/web".into(),
        },
        workspace_deps: Vec::new(),
        npm: None,
    };

    let req_uri = uri.clone();
    let (r1, r2, r3, r4) = spawn_blocking(move || {
        let delays = [Duration::ZERO];
        let published = upload_packed_npm(
            &upload,
            &req_uri,
            "tok",
            &packed,
            "@acme/web@1.0.0",
            "",
            &delays,
        );
        let already = upload_packed_npm(
            &upload,
            &req_uri,
            "tok",
            &packed,
            "@acme/web@1.0.0",
            "",
            &delays,
        );
        let rate_limited = upload_packed_npm(
            &upload,
            &req_uri,
            "tok",
            &packed,
            "@acme/web@1.0.0",
            "",
            &delays,
        );
        let otp = upload_packed_npm(
            &upload,
            &req_uri,
            "tok",
            &packed,
            "@acme/web@1.0.0",
            "",
            &delays,
        );
        (published, already, rate_limited, otp)
    })
    .await
    .expect("join");

    assert_eq!(r1.expect("201"), None);
    assert_eq!(r2.expect("409").as_deref(), Some("already"));
    assert!(r3.expect_err("429").is::<RateLimited>());
    SnapshotScope::new()
        .literal(&uri, "<registry>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                "npm_publish_401_otp_error",
                format!("{:#}", r4.expect_err("401 otp"))
            );
        });
}

#[test]
fn bun_publisher_override_preserves_query_when_pnpm_lockfile_detected() {
    use indoc::indoc;
    use verctl_core::config::Config;
    use verctl_core::publisher_spec::{NpmPacker, Publisher};

    use crate::publisher::registry_check;

    let suite = Suite::new("npm-bun-override-fallback");
    let root = suite.scenario("pnpm-with-bun-override");
    root.file(
        "package.json",
        r#"{"name": "@acme/pkg", "version": "1.0.0"}"#,
    );
    root.file("pnpm-lock.yaml", "");
    let config = Config::parse(indoc! {"
        packages:
          - name: pkg
            path: package.json
        publishers:
          bun:
            query: [custom-query, '{name}@{version}']
    "})
    .expect("parse config");

    let publisher = Publisher::of(&config, &config.packages[0], root.path()).expect("publisher");
    let Publisher::Npm {
        packer,
        recipe: _,
        options: _,
    } = publisher
    else {
        panic!("expected Publisher::Npm, got {publisher:?}");
    };
    assert_eq!(packer, NpmPacker::Pnpm);

    let check = registry_check(&config, &config.packages[0], root.path(), "1.0.0").expect("check");
    assert_eq!(
        check,
        Check::Query {
            argv: vec!["custom-query".to_owned(), "@acme/pkg@1.0.0".to_owned()],
            dir: root.path().to_path_buf(),
        }
    );
}

#[test]
fn upload_npm_direct_reports_pack_failure_as_stopped_error() {
    use verctl_registry::CratesIo;

    use crate::publish::Entry;
    use crate::publish::burst::{BurstHandling, CrateSlot};
    use crate::publish::upload::{UploadEnv, UploadRunner};

    let suite = Suite::new("publish-npm-direct-pack-fail");
    let root = suite.scenario("missing");
    let npm = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access: NpmAccess::Public,
        auth: NpmAuth::Token,
        provenance: NpmProvenance::Never,
        dist_tag: "latest".into(),
    };
    let entry = Entry {
        name: "@acme/web".into(),
        version: "1.0.0".into(),
        noun: "package".into(),
        label: "bun (npmjs)".into(),
        argv: Vec::new(),
    };
    let upload = Upload {
        name: "@acme/web".into(),
        version: "1.0.0".into(),
        manifest: root.path().join("missing/package.json"),
        argv: Vec::new(),
        check: Check::Npm {
            registry: npm.registry.clone(),
            name: "@acme/web".into(),
        },
        workspace_deps: Vec::new(),
        npm: Some(npm.clone()),
    };
    let mut burst = BurstHandling::release_only();
    let mut runner = UploadRunner {
        crates_io: CratesIo::PUBLIC,
        burst: &mut burst,
        created: Vec::new(),
        deferred: Vec::new(),
        pending_trust: Vec::new(),
        warnings: Vec::new(),
    };
    let upload_env = UploadEnv {
        token: Some(("NPM_TOKEN", "tok")),
        registry_token: None,
        extra: &[],
        dir: None,
    };
    let err = runner
        .upload_npm_direct(
            &entry,
            &upload,
            &npm,
            "@acme/web@1.0.0",
            &upload_env,
            CrateSlot::Update,
        )
        .expect_err("missing manifest dir must fail packing");
    assert!(
        format!("{:#}", err.error).contains("@acme/web@1.0.0"),
        "expected package coordinate in error, got: {:#}",
        err.error
    );
}
