use std::collections::{BTreeMap, BTreeSet};
use std::{fs, slice};

use ctl_core::input::Input;
use indoc::indoc;
use verctl_core::config::MacosSigning;
use verctl_core::stop::Record;
use verctl_git as git;
use verctl_github::ReleaseState;
use verctl_test_support::{Suite, TestRepo};

use super::super::{
    AssetJob, Count, DeclaredTargets, PUBLIC, Plan, Registry, cargo_packages_at, checked_bundle,
    group, group_with, state_of, state_of_with, uploads_listed_with, write_github_output,
};
use super::{Answer, at, calls, draft, entry, finished, immutable, incomplete, target, upload};
use crate::assets::{BUNDLE, MatrixTarget};

#[test]
fn the_plan_writes_commits_pending_and_assets() {
    let suite = Suite::new("pending-github-output");
    let dir = suite.scenario("basic");
    let path = dir.path().join("output");
    let pending = group(vec![incomplete("demo", "0.4.6", at("aaa", 0))]);
    write_github_output(&pending, &path).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        indoc! {r#"
            commits=["aaa"]
            pending=true
            assets={"include":[]}
            declared=
            commit=aaa
        "#}
    );
    let nothing = dir.path().join("nothing");
    write_github_output(&Plan::default(), &nothing).unwrap();
    assert_eq!(
        fs::read_to_string(&nothing).unwrap(),
        indoc! {r#"
            commits=[]
            pending=false
            assets={"include":[]}
            declared=
            commit=
        "#}
    );
}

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
        None,
    );
    assert_eq!(ext_pending.assets, Vec::<AssetJob>::new());
    assert_eq!(ext_pending.commits[0].declared, ["App.pkg"]);
}

#[test]
fn pending_github_output_emits_per_target_macos_signing_modes() {
    let suite = Suite::new("pending-macos-signing");
    let dir = suite.scenario("output");
    let path = dir.path().join("output");
    let declared = [
        target("linux-x64"),
        target("darwin-arm64"),
        target("macos-pkg"),
    ];
    let signing = BTreeMap::from([
        ("linux-x64".to_owned(), MacosSigning::None),
        ("darwin-arm64".to_owned(), MacosSigning::App),
        ("macos-pkg".to_owned(), MacosSigning::Installer),
    ]);
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Missing,
        &ReleaseState::default(),
        &declared,
        "v0.4.6",
        None,
    );
    let pending = group_with(
        vec![state],
        &BTreeSet::new(),
        &signing,
        &BTreeMap::new(),
        None,
    );
    write_github_output(&pending, &path).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    let assets_line = written
        .lines()
        .find(|line| line.starts_with("assets="))
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(assets_line.trim_start_matches("assets=")).unwrap();
    let modes: BTreeMap<String, String> = json["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["id"].as_str().unwrap().to_owned(),
                row["macos_signing"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        modes,
        BTreeMap::from([
            ("darwin-arm64".to_owned(), "app".to_owned()),
            ("linux-x64".to_owned(), "none".to_owned()),
            ("macos-pkg".to_owned(), "installer".to_owned()),
        ])
    );
}

#[test]
fn pending_github_output_emits_target_triples() {
    let suite = Suite::new("pending-triples");
    let dir = suite.scenario("output");
    let path = dir.path().join("output");
    let declared = [
        MatrixTarget {
            triple: "x86_64-unknown-linux-musl".to_owned(),
            ..target("linux-x64-musl")
        },
        MatrixTarget {
            triple: "aarch64-unknown-linux-musl".to_owned(),
            ..target("linux-arm64-musl")
        },
        MatrixTarget {
            triple: "aarch64-apple-darwin".to_owned(),
            ..target("darwin-arm64")
        },
        MatrixTarget {
            triple: String::new(),
            ..target("custom-raw")
        },
    ];
    let state = state_of(
        &entry("demo", "0.10.0-rc.1"),
        at("bbb", 0),
        Registry::Missing,
        &ReleaseState::default(),
        &declared,
        "v0.10.0-rc.1",
        None,
    );
    let pending = group(vec![state]);
    write_github_output(&pending, &path).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    let assets_line = written
        .lines()
        .find(|line| line.starts_with("assets="))
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(assets_line.trim_start_matches("assets=")).unwrap();
    let triples: BTreeMap<&str, &str> = json["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["id"].as_str().unwrap(), row["triple"].as_str().unwrap()))
        .collect();
    assert_eq!(
        triples,
        BTreeMap::from([
            ("custom-raw", ""),
            ("darwin-arm64", "aarch64-apple-darwin"),
            ("linux-arm64-musl", "aarch64-unknown-linux-musl"),
            ("linux-x64-musl", "x86_64-unknown-linux-musl"),
        ])
    );
}

#[test]
fn multi_file_raw_outputs_emit_all_declared_names_and_asset_paths() {
    let suite = Suite::new("pending-multi-raw");
    let dir = suite.scenario("output");
    let path = dir.path().join("output");
    let bundle = MatrixTarget {
        id: "macos-bundle".to_owned(),
        machine: "xcode-27".to_owned(),
        labels: vec!["xcode-27".to_owned()],
        os: "darwin".to_owned(),
        arch: "arm64".to_owned(),
        triple: String::new(),
        asset: "app.pkg".to_owned(),
    };
    let outputs = BTreeMap::from([(
        "macos-bundle".to_owned(),
        vec![
            "app.pkg".to_owned(),
            "App.app.zip".to_owned(),
            "app.mobileconfig".to_owned(),
        ],
    )]);
    let signing = BTreeMap::from([("macos-bundle".to_owned(), MacosSigning::Installer)]);

    let state = state_of_with(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &draft(&["app.pkg", "App.app.zip"]),
        slice::from_ref(&bundle),
        &outputs,
        "v0.4.6",
        None,
    );
    assert!(!state.complete);
    let pending = group_with(vec![state], &BTreeSet::new(), &signing, &outputs, None);
    assert_eq!(pending.assets.len(), 1);
    assert_eq!(
        pending.assets[0].assets,
        ["app.pkg", "App.app.zip", "app.mobileconfig"]
    );
    assert_eq!(
        pending.assets[0].asset_paths,
        indoc! {"
            app.pkg
            App.app.zip
            app.mobileconfig
        "}
        .trim_end()
    );
    let nested_state = state_of_with(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &draft(&[]),
        slice::from_ref(&bundle),
        &outputs,
        "v0.4.6",
        None,
    );
    let nested = group_with(
        vec![nested_state],
        &BTreeSet::new(),
        &signing,
        &outputs,
        Some("apps/cli"),
    );
    assert_eq!(
        nested.assets[0].asset_paths,
        indoc! {"
            apps/cli/app.pkg
            apps/cli/App.app.zip
            apps/cli/app.mobileconfig
        "}
        .trim_end()
    );
    write_github_output(&pending, &path).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("declared=app.pkg,App.app.zip,app.mobileconfig"),
        "{written}"
    );

    let immutable_state = state_of_with(
        &entry("demo", "0.4.6"),
        at("bbb", 0),
        Registry::Listed,
        &immutable(&["app.pkg", "App.app.zip"]),
        &[bundle],
        &outputs,
        "v0.4.6",
        None,
    );
    assert_eq!(
        immutable_state.shortfall.map(|s| s.assets),
        Some(vec!["app.mobileconfig".to_owned()])
    );
}

#[test]
fn target_ids_skips_assets_attest_setting() {
    let parsed: DeclaredTargets = Input::new(
        ".config/ver.yaml",
        indoc! {"
            assets:
              attest: true
              macos-bundle:
                format: raw
        "},
    )
    .parse()
    .unwrap();
    assert_eq!(parsed.assets.unwrap().0, ["macos-bundle"]);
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
