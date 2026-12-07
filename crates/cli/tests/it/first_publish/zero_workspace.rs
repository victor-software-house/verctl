use indoc::{formatdoc, indoc};
use serde_json::json;

use super::mocks::{accepts, entries, live_on_crates_io, new_release, pending_on_crates_io};
use super::{BOTH, World, body_of, bootstrap, count, release, report};
use crate::common;
use crate::common::{Root, Suite};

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
