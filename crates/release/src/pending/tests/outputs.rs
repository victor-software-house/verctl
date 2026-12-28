use std::{
    collections::{BTreeMap, BTreeSet},
    fs, slice,
};

use ctl_core::input::Input;
use indoc::indoc;
use verctl_core::config::MacosSigning;
use verctl_github::ReleaseState;
use verctl_test_support::Suite;

use super::{at, draft, entry, immutable, incomplete, target};
use crate::{
    assets::MatrixTarget,
    pending::{
        DeclaredTargets, Plan, Registry, group, group_with, state_of, state_of_with,
        write_github_output,
    },
};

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
        ["app.pkg", "App.app.zip", "app.mobileconfig"]
            .map(str::to_owned)
            .to_vec(),
    )]);
    let signing = BTreeMap::from([("macos-bundle".to_owned(), MacosSigning::Installer)]);

    let state = state_of_with()
        .entry(&entry("demo", "0.4.6"))
        .commit(at("bbb", 0))
        .presence(Registry::Listed)
        .release(&draft(&["app.pkg", "App.app.zip"]))
        .declared(slice::from_ref(&bundle))
        .outputs(&outputs)
        .assets_tag("v0.4.6")
        .call();
    assert!(!state.complete);
    let pending = group_with(
        vec![state],
        &BTreeSet::new(),
        &signing,
        &BTreeMap::new(),
        &outputs,
        None,
    );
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
    let nested_state = state_of_with()
        .entry(&entry("demo", "0.4.6"))
        .commit(at("bbb", 0))
        .presence(Registry::Listed)
        .release(&draft(&[]))
        .declared(slice::from_ref(&bundle))
        .outputs(&outputs)
        .assets_tag("v0.4.6")
        .call();
    let nested = group_with(
        vec![nested_state],
        &BTreeSet::new(),
        &signing,
        &BTreeMap::new(),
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

    let immutable_state = state_of_with()
        .entry(&entry("demo", "0.4.6"))
        .commit(at("bbb", 0))
        .presence(Registry::Listed)
        .release(&immutable(&["app.pkg", "App.app.zip"]))
        .declared(&[bundle])
        .outputs(&outputs)
        .assets_tag("v0.4.6")
        .call();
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
