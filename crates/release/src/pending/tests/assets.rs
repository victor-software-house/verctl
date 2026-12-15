use ctl_core::input::Input;
use indoc::indoc;
use rstest::rstest;
use verctl_core::config::{Assets, Config, MacosSigning};

use super::super::{
    AssetJob, DeclaredTargets, Registry, Shortfall, checked_targets, group, state_of,
};
use super::{at, draft, entry, finished, immutable, target};
use crate::assets::MatrixTarget;

fn ids(targets: &[MatrixTarget]) -> Vec<&str> {
    targets.iter().map(|target| target.id.as_str()).collect()
}

#[test]
fn assets_turned_off_count_for_nothing() {
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &finished(&[]),
        &[],
        "v0.4.6",
        None,
    );
    assert!(group(vec![state]).is_empty());
}

#[test]
fn only_a_missing_asset_keeps_the_commit_pending() {
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 1),
        Registry::Listed,
        &finished(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    let pending = group(vec![state]);
    assert_eq!(pending.commits.len(), 1);
    assert_eq!(
        pending.assets,
        [AssetJob {
            commit: "aaa".into(),
            id: "darwin-arm64".into(),
            labels: vec!["darwin-arm64-runner".into()],
            tag: "v0.4.6".into(),
            asset: "demo-darwin-arm64.tar.gz".into(),
            assets: vec!["demo-darwin-arm64.tar.gz".into()],
            asset_paths: "demo-darwin-arm64.tar.gz".into(),
            macos_signing: MacosSigning::None,
            triple: "triple".into(),
            job_timeout_minutes: 90,
        }]
    );
}

/// A draft waits for `release` to publish it, even with every asset.
#[test]
fn a_draft_with_every_asset_is_pending_and_builds_nothing() {
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &draft(&["demo-darwin-arm64.tar.gz", "demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    assert!(!state.complete);
    let pending = group(vec![state]);
    assert_eq!(pending.commits.len(), 1);
    assert_eq!(pending.assets, []);
}

#[test]
fn a_draft_missing_an_asset_builds_only_that_asset() {
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &draft(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    let pending = group(vec![state]);
    assert_eq!(pending.commits.len(), 1);
    let jobs: Vec<&str> = pending.assets.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(jobs, ["darwin-arm64"]);
}

/// A published Release GitHub keeps immutable takes no asset, so it
/// counts complete, plans no asset job, and leaves a warning.
#[test]
fn an_immutable_release_missing_an_asset_is_complete_with_a_shortfall() {
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &immutable(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    assert!(state.complete);
    let pending = group(vec![state]);
    assert!(pending.is_empty());
    assert_eq!(pending.assets, []);
    assert_eq!(
        pending.shortfalls,
        [Shortfall {
            tag: "v0.4.6".into(),
            assets: vec!["demo-darwin-arm64.tar.gz".into()],
        }]
    );
    assert_eq!(
        pending.shortfalls[0].to_string(),
        "release v0.4.6 is published and immutable without demo-darwin-arm64.tar.gz; a later version must ship them"
    );
}

/// A published Release GitHub keeps mutable still takes assets, so only
/// the missing target is planned.
#[test]
fn a_mutable_release_missing_an_asset_stays_pending_for_that_target() {
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &finished(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    assert!(!state.complete);
    let pending = group(vec![state]);
    assert_eq!(pending.commits.len(), 1);
    let jobs: Vec<&str> = pending.assets.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(jobs, ["darwin-arm64"]);
    assert_eq!(pending.shortfalls, []);
}

/// An immutable Release that contains every asset warns of nothing.
#[test]
fn an_immutable_release_with_every_asset_has_no_shortfall() {
    let declared = [target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &immutable(&["demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    assert_eq!(group(vec![state]).shortfalls, []);
}

/// A target added after a release leaves that release complete: its
/// version commit declared only `linux-x64`, and the Release has it.
#[test]
fn a_target_added_after_a_release_does_not_reopen_it() {
    let targets = [target("linux-x64"), target("darwin-arm64")];
    let uploaded = ["demo-linux-x64.tar.gz".to_owned()];
    let checked =
        checked_targets(&targets, &uploaded, || Ok(Some(vec!["linux-x64".into()]))).unwrap();
    assert_eq!(ids(&checked), ["linux-x64"]);
    let release = finished(&["demo-linux-x64.tar.gz"]);
    let state = state_of(
        &entry("demo", "0.0.1"),
        at("aaa", 1),
        Registry::Listed,
        &release,
        &checked,
        "v0.0.1",
        None,
    );
    assert!(state.complete);
}

#[test]
fn a_target_the_release_commit_declared_is_still_owed() {
    let targets = [target("linux-x64"), target("darwin-arm64")];
    let uploaded = ["demo-linux-x64.tar.gz".to_owned()];
    let declared = || Ok(Some(vec!["linux-x64".into(), "darwin-arm64".into()]));
    assert_eq!(
        ids(&checked_targets(&targets, &uploaded, declared).unwrap()),
        ["linux-x64", "darwin-arm64"]
    );
}

/// An old revision may contain keys the current schema refuses. Only its
/// target ids are read, so those keys do not matter. A target sits
/// directly under `assets`, beside the settings, as verctl's own
/// `.config/ver.yaml` writes it; 0.8.1 read an `assets.targets` key no config
/// defines, and so released with no assets.
#[test]
fn an_old_config_names_its_targets_whatever_else_it_holds() {
    let declared: DeclaredTargets = Input::new(
        "old.yaml",
        indoc! {"
            drivers: {}
            a_key_removed_later: true
            assets:
              bin: demo
              prepare: [true]
              build: [true]
              binary: target/{triple}/release/{bin}
              linux-x64: {}
              darwin-arm64:
                runner: arm64
        "},
    )
    .parse()
    .unwrap();
    assert_eq!(declared.assets.unwrap().0, ["linux-x64", "darwin-arm64"]);
}

const PACKED_SETTINGS_YAML: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
    assets:
      bin: demo
      prepare: [rustup]
      build: [cargo]
      dir: dist
      files: [demo]
      generated:
        - path: share/demo.txt
          run: [spec]
      linux-x64: {}
"};

const SINGLE_BINARY_SETTINGS_YAML: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
    assets:
      binary: target/{triple}/release/{bin}
      linux-x64: {}
"};

/// Every setting [`Assets::SETTINGS`] names is a field of the schema, so
/// none of them can be read as a target.
#[rstest]
#[case::packed(PACKED_SETTINGS_YAML)]
#[case::single_binary(SINGLE_BINARY_SETTINGS_YAML)]
fn asset_settings_are_not_read_as_targets(#[case] yaml: &str) {
    let config = Config::parse(yaml).unwrap();
    let assets = config.assets.unwrap();
    assert_eq!(assets.targets.keys().collect::<Vec<_>>(), ["linux-x64"]);
    let ids = Input::new("config.yaml", yaml)
        .parse::<DeclaredTargets>()
        .unwrap()
        .assets
        .unwrap()
        .0;
    assert_eq!(ids, ["linux-x64"], "{yaml}");
}

/// Every key in [`Assets::SETTINGS`] is exercised once across the schema
/// fixtures above.
#[test]
fn the_asset_settings_match_the_schema() {
    let mut seen: Vec<&str> = [PACKED_SETTINGS_YAML, SINGLE_BINARY_SETTINGS_YAML]
        .into_iter()
        .flat_map(|yaml| {
            Assets::SETTINGS
                .iter()
                .copied()
                .filter(move |key| yaml.contains(&format!("  {key}:")))
        })
        .collect();
    seen.sort_unstable();
    let mut settings = Assets::SETTINGS.to_vec();
    settings.sort_unstable();
    assert_eq!(seen, settings, "each setting is exercised once");
}

#[test]
fn a_commit_with_no_config_owes_no_asset() {
    let targets = [target("linux-x64")];
    assert_eq!(
        ids(&checked_targets(&targets, &[], || Ok(None)).unwrap()),
        Vec::<&str>::new()
    );
}

/// The old config is read only for a release that lacks an asset, so a
/// complete release never needs it to parse.
#[test]
fn a_complete_release_never_reads_its_old_config() {
    let targets = [target("linux-x64")];
    let uploaded = ["demo-linux-x64.tar.gz".to_owned()];
    let checked = checked_targets(&targets, &uploaded, || {
        panic!("the old config was read for a complete release")
    })
    .unwrap();
    assert_eq!(ids(&checked), ["linux-x64"]);
}
