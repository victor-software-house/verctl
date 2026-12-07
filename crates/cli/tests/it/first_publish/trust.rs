use indoc::indoc;
use rstest::rstest;
use serde_json::json;

use super::mocks::{
    absent, accepts, accepts_trustpub_only, entries, entry, live_on_crates_io, new_release,
    pending_on_crates_io,
};
use super::{
    BOTH, OWNER_TOKEN, World, bootstrap, count, no_requests, received, report, rows, standalone,
    trust, workspace,
};
use crate::common;
use crate::common::mocks::allow_token_publishes;
use crate::common::{Suite, printed, raw_output};

/// A crate with no entry gets one `POST` with the exact body.
#[tokio::test]
async fn trust_adds_a_missing_entry() {
    let suite = Suite::new("first-publish-trust-adds-missing");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(&world.api, "demo", Vec::new()).await;
    accepts(&world.api, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(rows(&output), [json!({ "name": "demo", "state": "added" })]);
    assert_eq!(count(&world.api, "POST").await, 1);
}

/// An entry that names the repository and the workflow is left alone, and a
/// second run sends no `POST`.
#[tokio::test]
async fn trust_leaves_a_matching_entry() {
    let suite = Suite::new("first-publish-trust-leaves-matching");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(
        &world.api,
        "demo",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(
        rows(&output),
        [json!({ "name": "demo", "state": "already-set" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// An entry for another repository stays, and this repository's entry is
/// added beside it: no `DELETE` and no `PATCH` is sent.
#[tokio::test]
async fn trust_adds_beside_a_foreign_entry() {
    let suite = Suite::new("first-publish-trust-beside-foreign");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(
        &world.api,
        "demo",
        vec![entry("other", "tool", "release.yml", 1)],
    )
    .await;
    accepts(&world.api, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(rows(&output), [json!({ "name": "demo", "state": "added" })]);
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "DELETE").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 0);
}

/// `--dry-run` lists the entry it would add and sends no `POST`.
#[tokio::test]
async fn trust_dry_run_sends_no_post() {
    let suite = Suite::new("first-publish-trust-dry-run");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    entries(&world.api, "demo", Vec::new()).await;
    let output = trust(
        &world,
        &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)],
        &["--dry-run"],
    );
    assert_eq!(
        rows(&output),
        [json!({ "name": "demo", "state": "would-add" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// A crate that contains 5 entries, none of them this repository's, fails
/// naming the crate and the limit, and sends no `POST` for it.
#[tokio::test]
async fn trust_fails_a_crate_at_the_limit() {
    let suite = Suite::new("first-publish-trust-at-limit");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    let foreign = (1..=5)
        .map(|id| entry("other", &format!("tool-{id}"), "release.yml", id))
        .collect();
    entries(&world.api, "demo", foreign).await;
    accepts(&world.api, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert!(!output.status.success(), "{}", printed(&output));
    insta::assert_snapshot!(raw_output(&output), @r#"
    {
      "crates": [
        {
          "name": "demo",
          "state": "failed",
          "message": "demo: has 5 trusted publisher entries, the crates.io limit of 5, and none names acme/demo and release.yml; remove one on crates.io"
        }
      ]
    }
    "#);
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// Without `VERCTL_OWNER_TOKEN` it fails naming the variable and sends no
/// request, a dry run included.
#[rstest]
#[case::apply("apply", &[])]
#[case::dry_run("dry-run", &["--dry-run"])]
#[tokio::test]
async fn trust_needs_the_owner_token(#[case] label: &str, #[case] extra: &[&str]) {
    let suite = Suite::new(&format!("first-publish-trust-needs-token-{label}"));
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    let output = trust(&world, &[], extra);
    assert!(!output.status.success(), "{}", printed(&output));
    assert!(
        printed(&output).contains("VERCTL_OWNER_TOKEN"),
        "{}",
        printed(&output)
    );
    assert_eq!(received(&world.api).await, no_requests());
}

/// A crate crates.io lacks fails with the bootstrap that publishes it, and
/// the crates after it are still handled.
#[tokio::test]
async fn trust_fails_a_missing_crate() {
    let suite = Suite::new("first-publish-trust-missing-crate");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.0.0")]);
    absent(&world, "demo").await;
    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert!(!output.status.success(), "{}", printed(&output));
    let text = printed(&output);
    assert!(
        text.contains("demo: missing from crates.io; run `verctl release bootstrap demo`"),
        "{text}"
    );
    assert_eq!(count(&world.api, "POST").await, 0);
}

/// When a crate already has this repository's trusted publisher entry but
/// `trustpub_only` is still false, `release trust --dry-run` reports
/// `would-enforce` without writing, and `release trust` sends only
/// `PATCH /crates/{name}` (0 `POST`) and reports `enforced`.
#[tokio::test]
async fn trust_enforces_trustpub_only_when_entry_already_exists() {
    let suite = Suite::new("first-publish-trust-enforces-existing");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    allow_token_publishes(&world.api, "demo").await;
    entries(
        &world.api,
        "demo",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    accepts_trustpub_only(&world.api, "demo").await;

    let preview = trust(
        &world,
        &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)],
        &["--dry-run"],
    );
    assert_eq!(
        rows(&preview),
        [json!({ "name": "demo", "state": "would-enforce" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 0);

    let applied = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(
        rows(&applied),
        [json!({ "name": "demo", "state": "enforced" })]
    );
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 1);
}

/// When a crate lacks both the entry and `trustpub_only`, `release trust`
/// creates the GitHub trusted publisher config (`POST`) strictly before
/// enabling `trustpub_only` (`PATCH`), so a failed `POST` never locks the
/// crate out.
#[tokio::test]
async fn trust_adds_entry_before_enforcing_trustpub_only() {
    let suite = Suite::new("first-publish-trust-post-before-patch");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    allow_token_publishes(&world.api, "demo").await;
    entries(&world.api, "demo", Vec::new()).await;
    accepts(&world.api, "demo").await;

    let output = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(rows(&output), [json!({ "name": "demo", "state": "added" })]);
    let writes: Vec<(String, String)> = received(&world.api)
        .await
        .into_iter()
        .filter(|(method, _)| method == "POST" || method == "PATCH")
        .collect();
    assert_eq!(
        writes,
        [
            (
                "POST".to_owned(),
                "/trusted_publishing/github_configs".to_owned(),
            ),
            ("PATCH".to_owned(), "/crates/demo".to_owned()),
        ]
    );
}

/// `--allow-token-publish`, `VERCTL_ALLOW_TOKEN_PUBLISH=true`, and
/// `trusted_publishing_only: false` in `.ctl/ver.yaml` all leave
/// `trustpub_only` unchanged.
#[tokio::test]
async fn trust_opt_outs_skip_enforcing_trustpub_only() {
    let suite = Suite::new("first-publish-trust-opt-outs");
    let world = World::new(&suite).await;
    standalone(world.root(), &[("demo", "0.1.0")]);
    live_on_crates_io(&world, "demo", "0.1.0").await;
    allow_token_publishes(&world.api, "demo").await;
    entries(
        &world.api,
        "demo",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;

    let by_flag = trust(
        &world,
        &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)],
        &["--allow-token-publish"],
    );
    assert_eq!(
        rows(&by_flag),
        [json!({ "name": "demo", "state": "already-set" })]
    );

    let by_env = trust(
        &world,
        &[
            ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
            ("VERCTL_ALLOW_TOKEN_PUBLISH", "true"),
        ],
        &[],
    );
    assert_eq!(
        rows(&by_env),
        [json!({ "name": "demo", "state": "already-set" })]
    );

    let _ = common::write_config(
        world.root(),
        indoc! {"
            trusted_publishing_only: false
            packages:
              - name: demo
                path: demo/Cargo.toml
        "},
    );
    let by_config = trust(&world, &[("VERCTL_OWNER_TOKEN", OWNER_TOKEN)], &[]);
    assert_eq!(
        rows(&by_config),
        [json!({ "name": "demo", "state": "already-set" })]
    );
    assert_eq!(count(&world.api, "PATCH").await, 0);
}

/// Adding a new workspace member (`demo-cli`) alongside an already-live member
/// (`demo-core`) that enforces `trustpub_only = true`: `release bootstrap`
/// publishes and patches only `demo-cli`, never uploading or patching
/// `demo-core`. With `--allow-token-publish`, it skips the `PATCH`.
#[tokio::test]
async fn bootstrap_only_touches_newly_created_member_and_respects_allow_token_publish() {
    let suite = Suite::new("first-publish-bootstrap-only-new-member");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.7.0").await;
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
        &["--allow-token-publish"],
    );
    let parsed = report(&output);
    assert_eq!(
        parsed["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(world.token_calls(), ["demo-cli r3gistry"]);
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 0);
    let notices = parsed["notices"].as_array().unwrap();
    assert!(
        notices.iter().any(|notice| notice
            .as_str()
            .is_some_and(|text| text.contains("demo-cli: --allow-token-publish skipped"))),
        "{notices:?}"
    );
}
