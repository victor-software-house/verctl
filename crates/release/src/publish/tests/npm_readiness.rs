use std::{env, path::PathBuf, time::Duration};

use rstest::rstest;
use serde_json::json;
use tokio::task::spawn_blocking;
use verctl_core::registry_token::{NewCrates, RegistryToken};
use verctl_registry::{
    Check, CratesIo,
    npm::{GITHUB_PACKAGES_REGISTRY, NPM_REGISTRY},
};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

use crate::{
    publish::{
        bootstrap_defer::{UploadAction, UploadPolicy, upload_action},
        burst::CrateSlot,
        npm_auth::resolve_npm_token,
        upload::{ListingCheck, UploadEnv, publish_checked_with_listing},
    },
    publisher::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmUpload, Upload},
};

#[rstest]
#[case::gh_packages_falls_back_to_github_token(
    Check::Npm {
        registry: GITHUB_PACKAGES_REGISTRY.to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    Some("gh_tok")
)]
#[case::gh_packages_explicit_registry_token_wins(
    Check::Npm {
        registry: "https://npm.pkg.github.com/".to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    Some("reg_tok"),
    Some("gh_tok"),
    Some("reg_tok")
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
#[case::spoofed_host_never_gets_github_token(
    Check::Npm {
        registry: "https://npm.pkg.github.com.evil.example".to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    None
)]
#[case::query_never_gets_github_token(
    Check::Query {
        argv: vec!["true".to_owned()],
        dir: PathBuf::from("."),
    },
    None,
    Some("gh_tok"),
    None
)]
fn upload_policy_routes_github_token_only_to_github_packages(
    #[case] check: Check,
    #[case] registry_tok: Option<&str>,
    #[case] github_token: Option<&str>,
    #[case] expected: Option<&str>,
) {
    let resolved = registry_tok.map(|val| {
        RegistryToken::resolve(Some(val.to_owned()), None, "NPM_TOKEN")
            .expect("valid token")
            .expect("some token")
    });
    let policy = UploadPolicy {
        registry_token: resolved.as_ref(),
        github_token,
        crates_io: CratesIo::PUBLIC,
        new_crates: &NewCrates::Off,
    };
    assert_eq!(policy.token_for(&check), expected);
}

#[tokio::test]
async fn upload_action_does_not_leak_github_token_to_non_github_registry() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/@acme%2funlisted"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let action_is_publish = spawn_blocking(move || {
        let upload = Upload::builder()
            .name("@acme/unlisted".to_owned())
            .version("1.0.0".to_owned())
            .manifest(PathBuf::from("package.json"))
            .argv(Vec::new())
            .check(Check::Npm {
                registry: uri,
                name: "@acme/unlisted".to_owned(),
            })
            .workspace_deps(Vec::new())
            .build();
        let policy = UploadPolicy {
            registry_token: None,
            github_token: Some("gh_secret"),
            crates_io: CratesIo::PUBLIC,
            new_crates: &NewCrates::Off,
        };
        let action = upload_action(
            &upload,
            "@acme/unlisted@1.0.0",
            CrateSlot::Update,
            &[],
            &policy,
            &[],
        )?;
        Ok::<_, anyhow::Error>(matches!(action, UploadAction::Publish))
    })
    .await
    .expect("join")
    .expect("upload_action outcome");
    assert!(action_is_publish, "404 returns Publish");

    let requests = server.received_requests().await.expect("recorded requests");
    assert_eq!(requests.len(), 1);
    assert!(
        !requests[0].headers.contains_key("authorization"),
        "upload_action must not send github_token to non-GitHub registries"
    );
}

#[tokio::test]
async fn upload_action_marks_already_listed_via_ranged_get_fallback() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let tarball_path = "/download/@acme/ready/1.0.0/ready.tgz";

    Mock::given(method("GET"))
        .and(path("/@acme%2fready"))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": format!("{uri}{tarball_path}") } } }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(tarball_path))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(405))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(tarball_path))
        .and(header("range", "bytes=0-0"))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(b"x".as_slice()))
        .expect(1)
        .mount(&server)
        .await;

    let action_is_listed = spawn_blocking(move || {
        let reg_token = RegistryToken::resolve(Some("reg_tok".to_owned()), None, "NPM_TOKEN")?
            .expect("reg token");
        let upload = Upload::builder()
            .name("@acme/ready".to_owned())
            .version("1.0.0".to_owned())
            .manifest(PathBuf::from("package.json"))
            .argv(Vec::new())
            .check(Check::Npm {
                registry: uri,
                name: "@acme/ready".to_owned(),
            })
            .workspace_deps(Vec::new())
            .build();
        let policy = UploadPolicy {
            registry_token: Some(&reg_token),
            github_token: Some("gh_secret"),
            crates_io: CratesIo::PUBLIC,
            new_crates: &NewCrates::Off,
        };
        let action = upload_action(
            &upload,
            "@acme/ready@1.0.0",
            CrateSlot::Update,
            &[],
            &policy,
            &[],
        )?;
        Ok::<_, anyhow::Error>(matches!(action, UploadAction::AlreadyListed))
    })
    .await
    .expect("join")
    .expect("upload_action outcome");
    assert!(
        action_is_listed,
        "HEAD 405 -> GET 206 returns AlreadyListed"
    );
}

#[test]
fn resolve_npm_token_uses_github_token_fallback_only_for_github_packages() {
    let gh_pkg = NpmUpload {
        packer: NpmPacker::Bun,
        registry: GITHUB_PACKAGES_REGISTRY.into(),
        access: NpmAccess::Restricted,
        auth: NpmAuth::Token,
        provenance: NpmProvenance::Never,
        dist_tag: "latest".into(),
    };
    let resolved = resolve_npm_token(&gh_pkg, "@acme/pkg", None, Some("gh_fallback"))
        .expect("github_token fallback authenticates GitHub Packages");
    assert!(!resolved.used_oidc);
    if env::var_os("GITHUB_TOKEN").is_none() {
        assert_eq!(resolved.token, "gh_fallback");
    }

    let npmjs = NpmUpload {
        registry: NPM_REGISTRY.into(),
        ..gh_pkg
    };
    let err = resolve_npm_token(&npmjs, "@acme/pkg", None, Some("gh_fallback"))
        .expect_err("github_token fallback must not authenticate registry.npmjs.org");
    assert_eq!(
        format!("{err:#}"),
        "npm token publish for @acme/pkg needs VERCTL_REGISTRY_TOKEN (or GITHUB_TOKEN for npm.pkg.github.com)"
    );
}

#[tokio::test]
async fn publish_checked_with_listing_skips_publisher_on_ranged_get_fallback() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let tarball_path = "/download/@acme/step/1.0.0/step.tgz";

    Mock::given(method("GET"))
        .and(path("/@acme%2fstep"))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": format!("{uri}{tarball_path}") } } }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(tarball_path))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(405))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(tarball_path))
        .and(header("range", "bytes=0-0"))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(b"x".as_slice()))
        .expect(1)
        .mount(&server)
        .await;

    let note = spawn_blocking(move || {
        let upload = Upload::builder()
            .name("@acme/step".to_owned())
            .version("1.0.0".to_owned())
            .manifest(PathBuf::from("package.json"))
            .argv(vec!["false".to_owned()])
            .check(Check::Npm {
                registry: uri,
                name: "@acme/step".to_owned(),
            })
            .workspace_deps(Vec::new())
            .build();
        let upload_env = UploadEnv {
            token: Some(("NPM_TOKEN", "reg_tok")),
            registry_token: None,
            github_token: Some("gh_secret"),
            extra: &[],
            dir: None,
        };
        publish_checked_with_listing(
            &upload,
            &upload_env,
            "",
            &[Duration::ZERO],
            ListingCheck::CheckFirst,
        )
    })
    .await
    .expect("join")
    .expect("already listed skips failing publisher");
    assert_eq!(note.as_deref(), Some("already"));
}
