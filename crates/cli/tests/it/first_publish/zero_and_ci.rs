use indoc::{formatdoc, indoc};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::{
    BOTH, OWNER_TOKEN, World, accepts, body_of, bootstrap, count, entries, live_on_crates_io,
    new_release, no_requests, pending_on_crates_io, received, release, report, standalone,
};
use crate::common;
use crate::common::{Root, Suite, printed, raw_output};

/// A virtual workspace at `0.0.0` with no CHANGELOG, committed as the tip of
/// `main`. `extra_config` appends top-level sections such as `assets:`.
fn zero_workspace(root: &Root<'_>, members: &[&str], extra_config: &str) {
    let _ = common::write_config(
        root,
        &formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
            {extra_config}"},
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
            version = "0.0.0"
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

/// A Cargo workspace at `0.0.0` whose members are absent from crates.io joins
/// `release bootstrap`, creates and trusts every member, and publishes
/// `v0.0.0` without requiring declared binary assets.
#[tokio::test]
async fn bootstrap_creates_a_zero_workspace_and_trusts_every_member() {
    let suite = Suite::new("first-publish-bootstrap-zero-workspace");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(
        world.root(),
        &["demo-core", "demo-cli"],
        indoc! {"
            assets:
              darwin-arm64: {}
              linux-x64: {}
        "},
    );
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.0.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.0.0").await;
    for name in ["demo-core", "demo-cli"] {
        entries(&world.api, name, Vec::new()).await;
        accepts(&world.api, name).await;
    }
    new_release(&world, "v0.0.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "released", "{parsed}");
    let mut trusted: Vec<String> = parsed["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(count(&world.api, "POST").await, 2);
    assert_eq!(count(&world.api, "PATCH").await, 2);
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(draft["draft"], true, "{draft}");
    let published = body_of(&world.github, "PATCH", "/repos/acme/demo/releases/1").await;
    assert_eq!(published["tag_name"], "v0.0.0", "{published}");
    assert_eq!(published["draft"], false, "{published}");
}

/// Without `--new`, an unbootstrapped `0.0.0` Cargo workspace stays out of
/// `release`; under `release bootstrap --dry-run` it plans `v0.0.0` and lists
/// every crate it would create and trust.
#[tokio::test]
async fn unbootstrapped_zero_workspace_stays_out_without_new() {
    let suite = Suite::new("first-publish-unbootstrapped-zero-ws");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(world.root(), &["demo-core", "demo-cli"], "");
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.0.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;

    let plain = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let plain_report = report(&plain);
    assert_eq!(
        plain_report["outcome"], "nothing-to-release",
        "{plain_report}"
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "POST").await, 0);

    let dry = bootstrap(&world, &[("GITHUB_TOKEN", "gh-token")], &["--dry-run"]);
    let dry_report = report(&dry);
    assert_eq!(dry_report["releases"], json!(["would create v0.0.0"]));
    let mut would_trust: Vec<String> = dry_report["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    would_trust.sort();
    assert_eq!(
        would_trust,
        [r#""demo-cli" "would-add""#, r#""demo-core" "would-add""#]
    );
}

/// A `0.0.0` Cargo workspace whose members are already listed on crates.io
/// without tag `v0.0.0` joins plain `release` and publishes `v0.0.0` without
/// re-uploading any crate.
#[tokio::test]
async fn a_listed_zero_workspace_without_a_tag_is_planned() {
    let suite = Suite::new("first-publish-listed-zero-ws");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(world.root(), &["demo-core", "demo-cli"], "");
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.0.0").await;
    live_on_crates_io(&world, "demo-cli", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;

    let output = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "released", "{parsed}");
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// A `0.0.0` Cargo workspace where one member is already listed at `0.0.0` and
/// another is still missing stays out of plain `release` and out of
/// `bootstrap` naming only the listed member, and joins once `--new` allows
/// the missing member.
#[tokio::test]
async fn partially_listed_zero_workspace_requires_new_for_missing_members() {
    let suite = Suite::new("first-publish-partial-zero-ws");
    let world = World::new(&suite).await;
    world.fake_cargo();
    zero_workspace(world.root(), &["demo-core", "demo-cli"], "");
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.0.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;

    let plain = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let plain_report = report(&plain);
    assert_eq!(
        plain_report["outcome"], "nothing-to-release",
        "{plain_report}"
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());

    let partial = bootstrap(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run", "demo-core"],
    );
    let partial_report = report(&partial);
    assert_eq!(
        partial_report["outcome"], "nothing-to-release",
        "{partial_report}"
    );

    let resume = bootstrap(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run", "demo-cli"],
    );
    let resume_report = report(&resume);
    assert_eq!(resume_report["releases"], json!(["would create v0.0.0"]));
}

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
