use indoc::indoc;
use rstest::rstest;
use serde_json::{Value, json};

use super::mocks::{
    absent, known_on_crates_io, live_on_crates_io, new_release, pending_on_crates_io,
};
use super::{
    OWNER_TOKEN, World, assert_only_reads, body_of, count, no_requests, proof_notices, received,
    release, report, standalone, workspace,
};
use crate::common;
use crate::common::{Suite, printed, raw_output};

/// With both tokens set, `--new` creates the missing member with the
/// registry token and uploads the listed crate's other member with the
/// trusted one, notes the creation, and passes the proof with a notice.
#[tokio::test]
async fn new_run_creates_a_missing_member_with_the_registry_token() {
    let suite = Suite::new("first-publish-new-creates-missing");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--new"],
    );
    let report = report(&output);
    assert_eq!(
        world.token_calls(),
        ["demo-cli r3gistry", "demo-core trust3d"]
    );
    let created = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "demo-cli")
        .unwrap();
    assert_eq!(created["note"], "created with the registry token");
    assert_eq!(
        proof_notices(&report, "registry", "demo-cli"),
        Vec::<&Value>::new()
    );
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// A standalone package at `0.0.0` that crates.io lacks joins the plan under
/// `--new`: it is uploaded with the registry token, and the draft
/// Release publishes last and creates tag `v0.0.0`.
#[tokio::test]
async fn new_run_plans_a_new_standalone_package() {
    let suite = Suite::new("first-publish-new-standalone");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--new"],
    );
    let report = report(&output);
    assert_eq!(world.token_calls(), ["demo r3gistry"]);
    assert_eq!(report["packages"][0]["name"], "demo");
    assert_eq!(
        report["packages"][0]["note"],
        "created with the registry token"
    );
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(draft["draft"], true, "{draft}");
    let published = body_of(&world.github, "PATCH", "/repos/acme/demo/releases/1").await;
    assert_eq!(published["tag_name"], "v0.0.0", "{published}");
    assert_eq!(published["draft"], false, "{published}");
    assert_eq!(count(&world.github, "POST").await, 1);
}

/// A `0.0.0` crates.io lists, with no tag, is planned without the flag: no
/// upload runs, and the run publishes its draft, which creates the tag.
#[tokio::test]
async fn a_listed_zero_without_a_tag_is_planned() {
    let suite = Suite::new("first-publish-listed-zero");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(&world, &[("GITHUB_TOKEN", "gh-token")], &[]);
    let report = report(&output);
    assert_eq!(report["packages"][0]["name"], "demo");
    assert_eq!(report["packages"][0]["note"], "already");
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    let draft = body_of(&world.github, "POST", "/repos/acme/demo/releases").await;
    assert_eq!(draft["tag_name"], "v0.0.0", "{draft}");
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// Without `--new`, a crate crates.io lacks fails the proof before the
/// draft: nothing is uploaded and GitHub takes no write.
#[tokio::test]
async fn without_new_a_missing_crate_still_fails_the_proof() {
    let suite = Suite::new("first-publish-without-new-fails");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    absent(&world, "demo-cli").await;
    new_release(&world, "v0.7.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &[],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "the release proof failed, and nothing was published:\ndemo-cli: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-cli` at the default branch's tip"
      }
    }
    "#);
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "POST").await, 0);
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// `--new` without `VERCTL_REGISTRY_TOKEN` fails before any request,
/// naming the variable and the workflow secret, whether or not a trusted
/// token is set.
#[rstest]
#[case::no_tokens("no-tokens", &[])]
#[case::trusted_token_only("trusted-only", &[("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d")])]
#[tokio::test]
async fn new_needs_the_registry_token(#[case] label: &str, #[case] envs: &[(&str, &str)]) {
    let suite = Suite::new(&format!("first-publish-new-needs-token-{label}"));
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    absent(&world, "demo").await;
    let output = release(&world, envs, &["--new"]);
    assert!(!output.status.success(), "{}", printed(&output));
    assert_eq!(
        raw_output(&output).trim(),
        indoc! {r#"
            {
              "status": "err",
              "schema_version": 1,
              "error": {
                "bin": "ver",
                "message": "--new needs VERCTL_REGISTRY_TOKEN: set it locally to the crates.io token that creates new crates (run `verctl release bootstrap` locally; CI uses OIDC trusted publishing only)"
              }
            }
        "#}
        .trim()
    );
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_eq!(received(&world.api).await, no_requests());
    assert_eq!(received(&world.github).await, no_requests());
}

/// With `--new`, the `trust` proof passes a crate crates.io lacks with a
/// notice to add its entry once the run creates it, where it fails a missing
/// crate as `Missing` otherwise. A plain `--new` adds no entry, so the notice
/// stays in the report as the prompt to run `release trust`, and the
/// `registry` notice, which the run resolved, does not.
#[tokio::test]
async fn new_run_passes_the_trust_proof_for_a_crate_it_creates() {
    let suite = Suite::new("first-publish-new-trust-proof");
    let world = World::new(&suite).await;
    world.fake_cargo();
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--new"],
    );
    let report = report(&output);
    assert_eq!(
        proof_notices(&report, "registry", "demo"),
        Vec::<&Value>::new()
    );
    let notice = json!({
        "row": "notice",
        "check": "trust",
        "message": "demo: crates.io lacks it; add its entry with `verctl release trust demo` after this run creates it",
    });
    assert!(
        report["proof"].as_array().unwrap().contains(&notice),
        "{}",
        report["proof"]
    );
    assert_eq!(world.token_calls(), ["demo r3gistry"]);
}

/// `release --dry-run --new` plans what `release --new` plans: a
/// standalone `0.0.0` package crates.io lacks, read from the index, with its
/// tag. Without the flag the same dry run plans nothing.
/// It reads GitHub for the tag and the Release, and writes nothing there.
#[tokio::test]
async fn dry_run_new_plans_what_the_run_plans() {
    let suite = Suite::new("first-publish-dry-run-new-plans");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[
            ("VERCTL_REGISTRY_TOKEN", "r3gistry"),
            ("GITHUB_TOKEN", "gh-token"),
        ],
        &["--dry-run", "--new"],
    );
    let planned = report(&output);
    assert_eq!(planned["outcome"], "released");
    assert_eq!(planned["packages"][0]["name"], "demo");
    assert_eq!(planned["releases"], json!(["would create v0.0.0"]));
    let notice = json!({
        "row": "notice",
        "check": "registry",
        "message": "demo: crates.io lacks it; this run creates it with the registry token",
    });
    assert!(
        planned["proof"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row == &notice),
        "{}",
        planned["proof"]
    );
    assert!(
        received(&world.index)
            .await
            .iter()
            .any(|(verb, route)| verb == "GET" && route == "/de/mo/demo")
    );
    let plain = report(&release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run"],
    ));
    assert_eq!(plain["outcome"], "nothing-to-release");
    assert_eq!(world.cargo_calls(), Vec::<String>::new());
    assert_only_reads(&world.github).await;
}

/// Under `--dry-run`, `--new` needs no registry token: the dry run plans as
/// the real run would, and a notice names `VERCTL_REGISTRY_TOKEN` when it is
/// unset. Only a real run fails without it. Both need `GITHUB_TOKEN` to read
/// the tag and the Release.
#[tokio::test]
async fn dry_run_new_needs_no_registry_token() {
    let suite = Suite::new("first-publish-dry-run-new-no-token");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    pending_on_crates_io(&world, "demo", "0.0.0").await;
    new_release(&world, "v0.0.0", &head).await;
    let output = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--dry-run", "--new"],
    );
    let planned = report(&output);
    assert_eq!(planned["packages"][0]["name"], "demo");
    let notices = planned["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{notices:?}");
    insta::assert_snapshot!(notices[0].as_str().unwrap(), @"a real run would fail: --new needs VERCTL_REGISTRY_TOKEN: set it locally to the crates.io token that creates new crates (run `verctl release bootstrap` locally; CI uses OIDC trusted publishing only)");
    let real = release(&world, &[], &["--new"]);
    assert!(!real.status.success(), "{}", printed(&real));
    insta::assert_snapshot!(raw_output(&real), @r#"
    {
      "status": "err",
      "schema_version": 1,
      "error": {
        "bin": "ver",
        "message": "--new needs VERCTL_REGISTRY_TOKEN: set it locally to the crates.io token that creates new crates (run `verctl release bootstrap` locally; CI uses OIDC trusted publishing only)"
      }
    }
    "#);
}
