use indoc::indoc;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::{OWNER_TOKEN, World, bootstrap, no_requests, received, release, report, standalone};
use crate::common;
use crate::common::{Suite, printed, raw_output};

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
