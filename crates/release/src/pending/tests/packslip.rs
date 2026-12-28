use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use indoc::indoc;
use rstest::rstest;
use verctl_core::stop::Record;
use verctl_git as git;
use verctl_github::ReleaseState;
use verctl_test_support::{Suite, TestRepo};

use super::super::{
    AssetJob, Count, PUBLIC, Registry, cargo_packages_at, checked_bundle, group, group_with,
    published_cargo_packages_at, state_of, uploads_listed_with, write_github_output,
};
use super::{Answer, at, calls, draft, entry, finished, immutable, incomplete, target, upload};
use crate::assets::{BUNDLE, MatrixTarget};

/// A draft that contains every tarball but not the bundle is still pending,
/// plans no asset job, and declares the bundle with the tarballs.
#[test]
fn a_draft_without_its_bundle_is_pending_and_plans_no_asset_job() {
    let suite = Suite::new("pending-draft-no-bundle");
    let dir = suite.scenario("output");
    let path = dir.path().join("output");
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &draft(&["demo-darwin-arm64.tar.gz", "demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        Some(BUNDLE),
    );
    assert!(!state.complete);
    assert_eq!(state.missing_assets, Vec::new());
    let pending = group(vec![state]);
    assert_eq!(pending.assets, Vec::new());
    write_github_output(&pending, &path).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    insta::assert_snapshot!(written, @r#"
    commits=["bbb"]
    pending=true
    assets={"include":[]}
    declared=demo-darwin-arm64.tar.gz,demo-linux-x64.tar.gz,packslip.sigstore.json
    commit=bbb
    "#);
}

/// With no Release yet, the bundle is still declared for the Release the
/// run creates.
#[test]
fn with_no_release_the_bundle_is_still_declared() {
    let declared = [target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Missing,
        &ReleaseState::default(),
        &declared,
        "v0.4.6",
        Some(BUNDLE),
    );
    let pending = group(vec![state]);
    assert_eq!(
        pending.commits[0].declared,
        ["demo-linux-x64.tar.gz", "packslip.sigstore.json"]
    );
}

/// A published Release with every tarball but no bundle is incomplete, and
/// complete once it contains the bundle.
#[test]
fn a_published_release_is_complete_with_its_bundle() {
    let declared = [target("linux-x64")];
    let bundle = Some(BUNDLE);
    let without = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &finished(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        bundle,
    );
    assert!(!without.complete);
    let with = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &finished(&["demo-linux-x64.tar.gz", "packslip.sigstore.json"]),
        &declared,
        "v0.4.6",
        bundle,
    );
    assert!(with.complete);
}

/// An immutable Release takes no bundle, so it is complete and reports the
/// bundle in its shortfall, as it does a missing tarball.
#[test]
fn an_immutable_release_without_its_bundle_is_a_shortfall() {
    let declared = [target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &immutable(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        Some(BUNDLE),
    );
    assert!(state.complete);
    assert_eq!(
        state.shortfall.map(|shortfall| shortfall.assets),
        Some(vec!["packslip.sigstore.json".to_owned()])
    );
}

/// A packslip added after a release leaves that release complete: its
/// version commit declared none, and the Release lacks a bundle.
#[test]
fn a_packslip_added_after_a_release_does_not_reopen_it() {
    let bundle = Some(BUNDLE);
    let none: [String; 0] = [];
    assert_eq!(checked_bundle(bundle, &none, || Ok(false)).unwrap(), None);
    assert_eq!(checked_bundle(bundle, &none, || Ok(true)).unwrap(), bundle);
    let uploaded = ["packslip.sigstore.json".to_owned()];
    let unread = || -> anyhow::Result<bool> { panic!("an uploaded bundle reads no config") };
    assert_eq!(checked_bundle(bundle, &uploaded, unread).unwrap(), bundle);
    assert_eq!(checked_bundle(None, &none, unread).unwrap(), None);
}

/// The plan hands the legs the assets HEAD's Release is expected to
/// contain, as comma-separated file names, even when HEAD's own config
/// names more.
#[test]
fn the_plan_hands_the_legs_the_expected_assets() {
    let suite = Suite::new("pending-expected-assets");
    let dir = suite.scenario("output");
    let path = dir.path().join("output");
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &draft(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    let pending = group(vec![incomplete("core", "0.3.1", at("bbb", 0)), state]);
    write_github_output(&pending, &path).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("declared=demo-darwin-arm64.tar.gz,demo-linux-x64.tar.gz"),
        "{written}"
    );
}

#[test]
fn external_targets_stay_declared_and_gate_completeness_without_matrix_jobs() {
    let suite = Suite::new("pending-external-targets");
    let dir = suite.scenario("output");
    let path = dir.path().join("output");
    let built = target("linux-x64");
    let external_target = MatrixTarget {
        id: "macos-pkg".to_owned(),
        machine: String::new(),
        labels: Vec::new(),
        os: String::new(),
        arch: String::new(),
        triple: String::new(),
        asset: "App.pkg".to_owned(),
    };
    let declared = [built, external_target];
    let external = BTreeSet::from(["macos-pkg".to_owned()]);

    // Both missing: declared includes both, matrix includes only linux-x64.
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &draft(&[]),
        &declared,
        "v0.4.6",
        None,
    );
    assert!(!state.complete);
    let pending = group_with(
        vec![state],
        &external,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
    );
    assert_eq!(pending.assets.len(), 1);
    assert_eq!(pending.assets[0].id, "linux-x64");
    write_github_output(&pending, &path).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("declared=demo-linux-x64.tar.gz,App.pkg\n"),
        "{written}"
    );
    let assets_line = written
        .lines()
        .find(|line| line.starts_with("assets="))
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(assets_line.trim_start_matches("assets=")).unwrap();
    let matrix_ids: Vec<&str> = json["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(matrix_ids, ["linux-x64"]);

    // Only external missing on a published immutable Release: shortfall
    // names App.pkg.
    let immutable_state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &immutable(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    assert_eq!(
        immutable_state.shortfall.as_ref().map(|s| s.assets.clone()),
        Some(vec!["App.pkg".to_owned()])
    );

    // External-only config: pending is true, declared has App.pkg, assets
    // matrix is empty.
    let only_external = [declared[1].clone()];
    let ext_only_state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &draft(&[]),
        &only_external,
        "v0.4.6",
        None,
    );
    assert!(!ext_only_state.complete);
    let ext_pending = group_with(
        vec![ext_only_state],
        &external,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
    );
    assert_eq!(ext_pending.assets, Vec::<AssetJob>::new());
    assert_eq!(ext_pending.commits[0].declared, ["App.pkg"]);
}

/// A workspace member added after an already-tagged release does not
/// reopen that release, does not query the registry, and does not alter
/// `Count` on a draft release.
#[test]
fn a_workspace_member_added_after_a_release_does_not_reopen_it() {
    let suite = Suite::new("pending-added-member");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "demo", Answer::Listed),
        upload(&dir, "demo-core", Answer::Unlisted),
    ];
    let mut count = Count::default();
    let listed = uploads_listed_with(
        &uploads,
        "crate",
        &draft(&[]),
        PUBLIC,
        Some(&mut count),
        |item| Ok(item.name != "demo-core"),
    )
    .unwrap();
    assert!(listed);
    assert_eq!(count.partial("v0.1.0".into(), Record::Unreadable), None);
    assert_eq!(calls(dir.path()), "demo\n");

    let owed = uploads_listed_with(&uploads, "crate", &finished(&[]), PUBLIC, None, |_| {
        Ok(true)
    })
    .unwrap();
    assert!(!owed);
}

/// `cargo_packages_at` resolves package names across single-crate to
/// workspace conversions and moved crate directories.
#[test]
fn cargo_packages_at_handles_refactors_and_moved_crates() {
    let suite = Suite::new("pending-cargo-packages");
    let repo = TestRepo::init(suite.scenario("refactors"));
    let root = repo.path();
    let root_manifest = root.join("Cargo.toml");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#},
    );
    repo.commit("v0.1.0");
    let single_sha = git::head_sha(root).unwrap();

    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/*", "crates/demo-excluded/*"]
            exclude = ["crates/demo-excluded"]
        "#},
    );
    repo.file(
        "crates/demo/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#},
    );
    repo.file(
        "crates/demo-core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-core"
            version = "0.1.0"
        "#},
    );
    repo.file(
        "crates/demo-core/tests/fixtures/nested/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-nested-fixture"
            version = "0.1.0"
        "#},
    );
    repo.file(
        "tests/fixtures/demo-extra/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-extra"
            version = "0.1.0"
        "#},
    );
    repo.file(
        "crates/demo-excluded/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-excluded"
            version = "0.1.0"
        "#},
    );
    repo.file(
        "crates/demo-excluded/sub/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-excluded-sub"
            version = "0.1.0"
        "#},
    );
    repo.file(
        "crates/demo-private/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-private"
            version = "0.1.0"
            publish = false
        "#},
    );
    repo.commit("extract demo-core");
    let workspace_sha = git::head_sha(root).unwrap();

    let single_names = cargo_packages_at(root, &single_sha, &root_manifest).unwrap();
    assert_eq!(single_names, BTreeSet::from(["demo".to_owned()]));

    // Non-members (nested and top-level fixtures), excluded directories and
    // their children, and `publish = false` members are excluded. A
    // publishable member that later moves to another directory still
    // matches by crate name.
    let workspace_names = cargo_packages_at(root, &workspace_sha, &root_manifest).unwrap();
    assert_eq!(
        workspace_names,
        BTreeSet::from(["demo".to_owned(), "demo-core".to_owned()])
    );

    // A crate that existed at `workspace_sha` and is still missing from the
    // registry causes `uploads_listed_with` to report the release
    // incomplete.
    let uploads = [
        upload(repo.root(), "demo", Answer::Listed),
        upload(repo.root(), "demo-core", Answer::Unlisted),
    ];
    let listed = uploads_listed_with(&uploads, "crate", &finished(&[]), PUBLIC, None, |item| {
        Ok(workspace_names.contains(&item.name))
    })
    .unwrap();
    assert!(!listed);
}

#[rstest]
#[case::publisher_none(
    Some(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
    "}),
    &[] as &[&str],
)]
#[case::marker_only(
    Some(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            marker: true
    "}),
    &[] as &[&str],
)]
#[case::absent_package(
    Some(indoc! {"
        packages:
          - name: other
            path: Cargo.toml
    "}),
    &[] as &[&str],
)]
#[case::crates_io_enabled(
    Some(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
    "}),
    &["demo"],
)]
#[case::no_config_at_tag(None, &["demo"])]
fn published_cargo_packages_at_respects_historical_publisher(
    #[case] config_at_tag: Option<&str>,
    #[case] expected: &[&str],
) {
    let suite = Suite::new("pending-published-cargo-packages");
    let repo = TestRepo::init(suite.scenario("repo"));
    let root = repo.path();
    let root_manifest = root.join("Cargo.toml");
    let config_path = root.join(".config/ver.yaml");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#},
    );
    if let Some(raw) = config_at_tag {
        repo.file(".config/ver.yaml", raw);
    }
    repo.commit("v0.1.0");
    let tag_sha = git::head_sha(root).unwrap();
    repo.file(
        ".config/ver.yaml",
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.commit("enable crates.io");

    let got =
        published_cargo_packages_at(root, &config_path, &tag_sha, "demo", &root_manifest).unwrap();
    let want: BTreeSet<String> = expected.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(got, want);
}
