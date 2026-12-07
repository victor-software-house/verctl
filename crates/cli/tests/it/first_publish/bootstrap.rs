use std::env;
use std::os::unix::fs::symlink;
use std::process::Command;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::mocks::{
    absent, accepts, entries, entry, index_after_publish, known_on_crates_io, new_release,
    pending_on_crates_io,
};
use super::{
    BOTH, World, assert_only_reads, base, bootstrap, count, no_requests, proof_notices, received,
    release, report, standalone, workspace,
};
use crate::common;
use crate::common::{Suite, printed, raw_output};

/// `release bootstrap` creates the missing member with the registry token and
/// adds its trusted publisher entry. An existing member (`demo-core`) that
/// already enforces `trustpub_only = true` is deferred to OIDC CI when no
/// `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set, leaving the draft Release open.
#[tokio::test]
async fn bootstrap_creates_a_crate_and_trusts_it() {
    let suite = Suite::new("first-publish-bootstrap-creates-trusts");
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
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let report = report(&output);
    assert_eq!(report["outcome"], "deferred-to-oidc");
    assert_eq!(
        report["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(world.token_calls(), ["demo-cli r3gistry"]);
    let created = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "demo-cli")
        .unwrap();
    assert_eq!(created["note"], "created with the registry token");
    let deferred = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "demo-core")
        .unwrap();
    assert_eq!(deferred["note"], "deferred to OIDC (trustpub_only)");
    assert_eq!(
        proof_notices(&report, "registry", "demo-cli"),
        Vec::<&Value>::new()
    );
    assert_eq!(
        proof_notices(&report, "trust", "demo-cli"),
        Vec::<&Value>::new()
    );
    let notices: Vec<&str> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|notice| notice.as_str().unwrap())
        .collect();
    insta::assert_snapshot!(notices.join("\n"), @"left draft Release unpublished because demo-core enforce trustpub_only on crates.io and require OIDC trusted publishing; rerun the release workflow in CI to publish them and finalize the tag");
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// Two crates named in one run are both created, and both get their entry.
#[tokio::test]
async fn bootstrap_creates_two_named_crates_in_one_run() {
    let suite = Suite::new("first-publish-bootstrap-two-named");
    let world = World::new(&suite).await;
    world.fake_cargo();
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
        &["demo-core", "demo-cli"],
    );
    let report = report(&output);
    let mut trusted: Vec<String> = report["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(count(&world.api, "POST").await, 2);
}

/// Naming a crate allows only that crate: another one crates.io lacks fails
/// the proof as it does without `--new`, and nothing is uploaded.
#[tokio::test]
async fn bootstrap_creates_only_the_crates_it_names() {
    let suite = Suite::new("first-publish-bootstrap-only-named");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    absent(&world, "demo-core").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &["demo-cli"],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "the release proof failed, and nothing was published:\ndemo-core: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-core` at the default branch's tip\ndemo-core: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-core` at the default branch's tip"
      }
    }
    "#);
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "POST").await, 0);
}

/// A name no crate of the repository has fails before any request, listing
/// the crates it has.
#[tokio::test]
async fn bootstrap_refuses_an_unknown_name() {
    let suite = Suite::new("first-publish-bootstrap-unknown-name");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let output = bootstrap(&world, &BOTH, &["nosuch"]);
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "no crate named nosuch goes to crates.io from this repository; its crates are demo-core, demo-cli"
      }
    }
    "#);
    assert_eq!(received(&world.api).await, no_requests());
    assert_eq!(received(&world.github).await, no_requests());
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
}

/// `release bootstrap --dry-run` needs neither crates.io token, only
/// `GITHUB_TOKEN` for its reads. It prints what both steps would do, the
/// release and the entry of each crate it would create, and writes nothing.
#[tokio::test]
async fn bootstrap_dry_run_needs_no_crates_io_token_and_lists_both_steps() {
    let suite = Suite::new("first-publish-bootstrap-dry-run");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = bootstrap(&world, &[("GITHUB_TOKEN", "gh-token")], &["--dry-run"]);
    let planned = report(&output);
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    assert_eq!(
        planned["trust"],
        json!([{ "name": "demo", "state": "would-add" }])
    );
    let notices = planned["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0]
            .as_str()
            .unwrap()
            .contains("VERCTL_REGISTRY_TOKEN")
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_only_reads(&world.github).await;
}

/// `--bootstrap` is no option of `release`.
#[tokio::test]
async fn the_bootstrap_flag_is_gone() {
    let suite = Suite::new("first-publish-bootstrap-flag-gone");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let output = release(&world, &[], &["--bootstrap"]);
    assert_eq!(output.status.code(), Some(2), "{}", printed(&output));
}

/// Options written before the verb reach `release bootstrap`: the crates.io
/// API and index named after `release` are the ones the run reads, and not
/// the production defaults the verb's own options use.
#[tokio::test]
async fn bootstrap_uses_the_options_written_before_the_verb() {
    let suite = Suite::new("first-publish-bootstrap-options-before");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = base(&world, &[("GITHUB_TOKEN", "gh-token")])
        .args(["--format", "json", "--color", "never", "release"])
        .args(["--crates-io-api", &world.api.uri()])
        .args(["--crates-io-index", &world.index.uri()])
        .args(["bootstrap", "--dry-run"])
        .output()
        .unwrap();
    let planned = report(&output);
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    assert_eq!(
        planned["trust"],
        json!([{ "name": "demo", "state": "would-add" }])
    );
    assert!(
        received(&world.api)
            .await
            .iter()
            .any(|(verb, route)| verb == "GET" && route == "/crates/demo/owners")
    );
    assert!(
        received(&world.index)
            .await
            .iter()
            .any(|(verb, route)| verb == "GET" && route == "/de/mo/demo")
    );
}

/// A crate the run may create whose upload finds the index already listing it,
/// while crates.io's owners still answer 404, is reported as already
/// published, and still gets its trusted publisher entry.
#[tokio::test]
async fn bootstrap_trusts_a_crate_the_index_already_lists() {
    let suite = Suite::new("first-publish-bootstrap-index-lists");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    world.mark_live("demo-core");
    index_after_publish(&world, "demo-core", "0.7.0").await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core/owners"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(3)
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core/owners"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "users": [{
                "id": 1,
                "login": "any-victor",
                "kind": "user",
                "url": "https://github.com/any-victor",
                "name": null,
            }]
        })))
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "crate": { "trustpub_only": false } })),
        )
        .mount(&world.api)
        .await;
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
    let report = report(&output);
    let mut trusted: Vec<String> = report["trust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| format!("{} {}", row["name"], row["state"]))
        .collect();
    trusted.sort();
    assert_eq!(trusted, [r#""demo-cli" "added""#, r#""demo-core" "added""#]);
    assert_eq!(world.token_calls(), ["demo-cli r3gistry"]);
    assert_eq!(count(&world.api, "POST").await, 2);
}

/// `release bootstrap` accepts global options written before the `release`
/// verb when invoked directly via `ver`.
#[tokio::test]
async fn bootstrap_runs_directly_via_ver_with_options_before_the_verb() {
    let suite = Suite::new("first-publish-bootstrap-direct-ver");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let bin = world.tools.dir("served-bin");
    symlink(env!("CARGO_BIN_EXE_ver"), bin.join("ver")).unwrap();
    let mut command = Command::new(bin.join("ver"));
    for (key, _) in env::vars_os() {
        if common::is_cleared(&key)
            || key
                .to_str()
                .is_some_and(|key| key == "CI" || key.starts_with("GITHUB_"))
        {
            command.env_remove(key);
        }
    }
    command
        .current_dir(world.repo())
        .env(
            "PATH",
            format!("{}:{}", bin.display(), env::var("PATH").unwrap_or_default()),
        )
        .env("GITHUB_API_URL", world.github.uri())
        .env("GITHUB_TOKEN", "gh-token")
        .env("COLUMNS", "400");
    let output = command
        .args(["--format", "json", "--color", "never", "release"])
        .args(["--crates-io-api", &world.api.uri()])
        .args(["--crates-io-index", &world.index.uri()])
        .args(["bootstrap", "--dry-run"])
        .output()
        .unwrap();
    let planned = report(&output);
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    assert!(
        received(&world.api)
            .await
            .contains(&("GET".to_owned(), "/crates/demo/owners".to_owned()))
    );
}
