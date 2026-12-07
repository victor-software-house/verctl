use indoc::indoc;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::mocks::{
    accepts, entries, entry, gh_not_found, index_after_publish, known_on_crates_io, newest_version,
    pending_on_crates_io,
};
use super::stage_missing::{link_member_dep, staged_release};
use super::{BOTH, World, assert_only_reads, bootstrap, count, release, report, workspace};
use crate::common;
use crate::common::{Suite, printed};

/// In a 3-tier workspace (`demo-core` existing -> `demo-mid` missing ->
/// `demo-top` existing `trustpub_only`), CI `--stage-missing` publishes only
/// `demo-core`, local `bootstrap` creates and trusts `demo-mid` while
/// deferring `demo-top`, and a CI rerun publishes `demo-top` and finalizes the
/// tag.
#[tokio::test]
async fn stage_missing_skips_existing_dependents_of_missing_crate_in_three_tier_dag() {
    let suite = Suite::new("first-publish-stage-missing-three-tier-dag");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-mid", "demo-top"]);
    link_member_dep(world.root(), "demo-mid", "demo-core");
    link_member_dep(world.root(), "demo-top", "demo-mid");
    let head = world.commit("feat: insert missing demo-mid between existing crates");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-mid", "0.7.0").await;
    known_on_crates_io(&world, "demo-top", "0.7.0").await;
    for name in ["demo-core", "demo-top"] {
        entries(
            &world.api,
            name,
            vec![entry("acme", "demo", "release.yml", 1)],
        )
        .await;
    }
    entries(&world.api, "demo-mid", Vec::new()).await;
    accepts(&world.api, "demo-mid").await;
    staged_release(&world, "v0.7.0", &head).await;

    let ci_env = [
        ("CI", "true"),
        ("GITHUB_ACTIONS", "true"),
        ("GITHUB_TOKEN", "gh-token"),
        ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
        ("VERCTL_STAGE_MISSING", "true"),
    ];
    let report_one = report(&release(&world, &ci_env, &[]));
    assert_eq!(report_one["outcome"], "awaiting-bootstrap", "{report_one}");
    assert_eq!(report_one["awaiting_bootstrap"], json!(["demo-mid"]));
    assert_eq!(world.token_calls(), ["demo-core trust3d"]);
    assert_eq!(count(&world.github, "PATCH").await, 0);

    let report_two = report(&bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    ));
    assert_eq!(report_two["outcome"], "deferred-to-oidc", "{report_two}");
    assert_eq!(
        report_two["trust"],
        json!([{ "name": "demo-mid", "state": "added" }])
    );
    assert_eq!(
        world.token_calls(),
        ["demo-core trust3d", "demo-mid r3gistry"]
    );
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 0);

    Mock::given(method("GET"))
        .and(path("/crates/demo-mid"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .with_priority(5)
        .mount(&world.api)
        .await;

    let report_three = report(&release(&world, &ci_env, &[]));
    assert_eq!(report_three["outcome"], "released", "{report_three}");
    assert_eq!(
        world.token_calls(),
        ["demo-core trust3d", "demo-mid r3gistry", "demo-top trust3d"]
    );
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// Running local `release bootstrap` before CI publishes an existing
/// `trustpub_only` prerequisite defers both the existing crate and its new
/// dependent without attempting `release trust` on the unpublished new crate.
#[tokio::test]
async fn bootstrap_before_ci_defers_new_dependent_without_trusting_it() {
    let suite = Suite::new("first-publish-bootstrap-before-ci-defers-new");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    link_member_dep(world.root(), "demo-cli", "demo-core");
    let head = world.commit("feat: add demo-cli depending on demo-core");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    staged_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "deferred-to-oidc", "{parsed}");
    assert_eq!(world.token_calls(), Vec::<String>::new());
    assert!(parsed.get("trust").is_none(), "{parsed}");
    let packages = parsed["packages"].as_array().unwrap();
    let core = packages
        .iter()
        .find(|pkg| pkg["name"] == "demo-core")
        .unwrap();
    let cli = packages
        .iter()
        .find(|pkg| pkg["name"] == "demo-cli")
        .unwrap();
    assert_eq!(core["note"], "deferred to OIDC (trustpub_only)", "{core}");
    assert_eq!(cli["note"], "deferred to OIDC (trustpub_only)", "{cli}");
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 0);
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// `--stage-missing --dry-run` plans eligible OIDC prerequisite crates only
/// when `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set, omits missing crates, and
/// performs no writes.
#[tokio::test]
async fn stage_missing_dry_run_plans_eligible_oidc_prerequisites_only() {
    let suite = Suite::new("first-publish-stage-missing-dry-run");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    link_member_dep(world.root(), "demo-cli", "demo-core");
    let head = world.commit("feat: add demo-cli depending on demo-core");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    staged_release(&world, "v0.7.0", &head).await;

    let without_oidc = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--stage-missing", "--dry-run"],
    );
    let parsed_without = report(&without_oidc);
    assert_eq!(parsed_without["outcome"], "awaiting-bootstrap");
    assert_eq!(parsed_without["packages"], json!([]));
    assert_eq!(parsed_without["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed_without["releases"],
        json!(["would create draft v0.7.0"])
    );

    let with_oidc = release(
        &world,
        &[
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
        ],
        &["--stage-missing", "--dry-run"],
    );
    let parsed_with = report(&with_oidc);
    assert_eq!(parsed_with["outcome"], "awaiting-bootstrap");
    assert_eq!(
        parsed_with["packages"],
        json!([{ "name": "demo-core", "version": "0.7.0", "via": "cargo", "note": null }])
    );
    assert_eq!(parsed_with["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed_with["releases"],
        json!(["would create draft v0.7.0"])
    );
    assert_only_reads(&world.github).await;
    assert_eq!(world.token_calls(), Vec::<String>::new());
}

/// `--new` and `--stage-missing` cannot both be enabled in one run.
#[tokio::test]
async fn stage_missing_and_new_cannot_be_combined() {
    let suite = Suite::new("first-publish-stage-missing-conflict");
    let world = World::new(&suite).await;
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let conflict = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--new", "--stage-missing"],
    );
    assert!(!conflict.status.success(), "{}", printed(&conflict));
    assert!(
        printed(&conflict).contains("--new and --stage-missing cannot be used together"),
        "{}",
        printed(&conflict)
    );
}

/// `--stage-missing` still fails hard without creating a draft when any proof
/// fails for a reason other than a crate missing from crates.io (such as an
/// existing crate lacking a declared owner).
#[tokio::test]
async fn stage_missing_still_fails_when_an_owner_proof_fails() {
    let suite = Suite::new("first-publish-stage-missing-owner-fails");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let _ = common::write_config(
        world.root(),
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let head = world.commit("chore: declare owners");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    Mock::given(method("GET"))
        .and(path("/crates/demo-core/owners"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "users": [{
                "id": 1,
                "login": "someone-else",
                "kind": "user",
                "url": "https://github.com/someone-else",
                "name": null,
            }]
        })))
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .mount(&world.api)
        .await;
    world.mark_live("demo-core");
    index_after_publish(&world, "demo-core", "0.6.0").await;
    newest_version(&world, "demo-core", "0.6.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&world.github)
        .await;

    let output = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--stage-missing"],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    assert!(
        printed(&output).contains("lacks owner any-victor"),
        "{}",
        printed(&output)
    );
    assert_eq!(
        count(&world.github, "POST").await,
        0,
        "no draft should open"
    );
}
