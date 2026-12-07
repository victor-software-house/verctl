use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use indoc::indoc;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request, Respond, ResponseTemplate};

use super::mocks::{
    accepts, entries, entry, known_on_crates_io, new_release, pending_on_crates_io,
};
use super::{
    BOTH, PublishResponder, World, bootstrap, count, report, uploaded_crate_name, workspace,
};
use crate::common;
use crate::common::mocks::allow_token_publishes;
use crate::common::{Suite, printed};

/// When `VERCTL_TRUSTED_PUBLISHING_TOKEN` is also set (CI `publish-new`),
/// `release bootstrap` publishes the existing `trustpub_only` member with the
/// OIDC token, creates and trusts the missing member with the registry token,
/// and finalizes the draft Release.
#[tokio::test]
async fn bootstrap_publishes_existing_trustpub_only_member_when_oidc_token_is_set() {
    let suite = Suite::new("first-publish-bootstrap-oidc-token");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    accepts(&world.api, "demo-cli").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = bootstrap(
        &world,
        &[
            BOTH[0],
            BOTH[1],
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &[],
    );
    let report = report(&output);
    assert_eq!(
        report["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(
        world.token_calls(),
        ["demo-cli r3gistry", "demo-core trust3d"]
    );
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// When an existing `trustpub_only` member (`demo-core`) is deferred during
/// local token-only bootstrap, any workspace crate depending on it (`demo-mid`,
/// even with `trustpub_only = false`) is deferred too, while an independent
/// missing crate (`demo-leaf`) is still created and trusted.
#[tokio::test]
async fn bootstrap_defers_transitive_workspace_dependents() {
    let suite = Suite::new("first-publish-bootstrap-transitive-defer");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-mid", "demo-leaf"]);
    let _ = common::write_config(
        world.root(),
        indoc! {"
            trusted_publishing_only: false
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    world.root().file(
        "demo-mid/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-mid"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { path = "../demo-core", version = "=0.7.0" }
        "#},
    );
    let head = world.commit("feat: link workspace dependency");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    known_on_crates_io(&world, "demo-mid", "0.7.0").await;
    allow_token_publishes(&world.api, "demo-mid").await;
    pending_on_crates_io(&world, "demo-leaf", "0.7.0").await;
    for name in ["demo-core", "demo-mid"] {
        entries(
            &world.api,
            name,
            vec![entry("acme", "demo", "release.yml", 1)],
        )
        .await;
    }
    entries(&world.api, "demo-leaf", Vec::new()).await;
    accepts(&world.api, "demo-leaf").await;
    new_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "deferred-to-oidc");
    assert_eq!(world.token_calls(), ["demo-leaf r3gistry"]);
    assert_eq!(
        parsed["trust"],
        json!([{ "name": "demo-leaf", "state": "added" }])
    );
    let packages = parsed["packages"].as_array().unwrap();
    let core = packages
        .iter()
        .find(|pkg| pkg["name"] == "demo-core")
        .unwrap();
    let mid = packages
        .iter()
        .find(|pkg| pkg["name"] == "demo-mid")
        .unwrap();
    assert_eq!(core["note"], "deferred to OIDC (trustpub_only)", "{core}");
    assert_eq!(mid["note"], "deferred to OIDC (trustpub_only)", "{mid}");
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// `PUT /crates/new` responder that returns `429` with a real `Retry-After`
/// header once for `rate_limited_crate`, then accepts all uploads normally.
struct RateLimitOnce {
    tools: PathBuf,
    target: &'static str,
    retry_after: &'static str,
    failed: AtomicBool,
}

/// `PUT /crates/new` responder that returns a fatal HTTP `500` for `target`
/// while accepting every earlier crate.
struct FailCrate {
    tools: PathBuf,
    target: &'static str,
}

impl Respond for RateLimitOnce {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let name = uploaded_crate_name(&request.body);
        if name == self.target && !self.failed.swap(true, Ordering::SeqCst) {
            return ResponseTemplate::new(429)
                .insert_header("Retry-After", self.retry_after)
                .set_body_json(json!({
                    "errors": [{
                        "detail": "You have published too many new crates in a short period of time."
                    }]
                }));
        }
        PublishResponder {
            tools: self.tools.clone(),
        }
        .record_and_accept(request)
    }
}

impl Respond for FailCrate {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let name = uploaded_crate_name(&request.body);
        if name == self.target {
            return ResponseTemplate::new(500).set_body_json(json!({
                "errors": [{ "detail": "unexpected registry failure" }]
            }));
        }
        PublishResponder {
            tools: self.tools.clone(),
        }
        .record_and_accept(request)
    }
}

/// When `release bootstrap` hits a real HTTP `429 Too Many Requests` with a
/// `Retry-After` header after creating `demo-core`, it trusts `demo-core`,
/// retries `PUT /crates/new` for `demo-cli` without re-packaging, registers
/// `demo-cli`, and publishes the draft Release into its tag.
#[tokio::test]
async fn bootstrap_trusts_created_batch_and_resumes_after_rate_limit() {
    let suite = Suite::new("first-publish-bootstrap-rate-limit-resume");
    let world = World::new(&suite).await;
    world.fake_cargo();
    Mock::given(method("PUT"))
        .and(path("/crates/new"))
        .respond_with(RateLimitOnce {
            tools: world.tools.path().to_path_buf(),
            target: "demo-cli",
            retry_after: "Sat, 19 Oct 2024 01:23:45 GMT",
            failed: AtomicBool::new(false),
        })
        .with_priority(1)
        .mount(&world.api)
        .await;
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    for name in ["demo-core", "demo-cli"] {
        entries(&world.api, name, Vec::new()).await;
        accepts(&world.api, name).await;
    }
    new_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let parsed = report(&output);
    let mut trusted: Vec<String> = parsed["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(
        world.cargo_calls().len(),
        2,
        "429 retry must reuse the packaged .crate without re-running cargo package: {:?}",
        world.cargo_calls()
    );
    assert_eq!(count(&world.api, "PUT").await, 3);
    assert_eq!(count(&world.api, "POST").await, 2);
    assert_eq!(count(&world.github, "PATCH").await, 1);
    let verctl_lines: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("verctl:"))
        .collect();
    insta::assert_snapshot!(verctl_lines.join("\n"), @"verctl: demo-cli@0.7.0 hit crates.io rate limit (try again after Sat, 19 Oct 2024 01:23:45 GMT); registered trusted publishing for 1 crate(s), waiting 0s before retrying");
}

/// When a later upload fails fatally during `release bootstrap`, crates already
/// created earlier in the same run still receive their trusted publisher entry
/// before the command exits non-zero.
#[tokio::test]
async fn bootstrap_trusts_created_crates_even_when_a_later_upload_fails() {
    let suite = Suite::new("first-publish-bootstrap-partial-failure");
    let world = World::new(&suite).await;
    world.fake_cargo();
    Mock::given(method("PUT"))
        .and(path("/crates/new"))
        .respond_with(FailCrate {
            tools: world.tools.path().to_path_buf(),
            target: "demo-cli",
        })
        .with_priority(1)
        .mount(&world.api)
        .await;
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(&world.api, "demo-core", Vec::new()).await;
    accepts(&world.api, "demo-core").await;
    new_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    assert_eq!(
        count(&world.api, "POST").await,
        1,
        "demo-core must still be trusted before exiting on demo-cli failure"
    );
    assert_eq!(count(&world.api, "PATCH").await, 1);
}
