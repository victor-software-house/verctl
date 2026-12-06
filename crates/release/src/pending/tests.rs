mod packslip_and_outputs;

use std::fs;
use std::path::Path;

use ctl_core::input::Input;
use indoc::{formatdoc, indoc};
use verctl_core::config::{Assets, Config, MacosSigning};
use verctl_core::stop::Record;
use verctl_git::VersionCommit;
use verctl_github::ReleaseState;
use verctl_registry::Check;
use verctl_test_support::{Root, Suite};

use super::{
    AssetJob, Count, DeclaredTargets, PUBLIC, Package, PackageState, Registry, Shortfall,
    checked_targets, group, state_of, uploads_listed,
};
use crate::assets::MatrixTarget;
use crate::publish;
use crate::publisher::Upload;

fn entry(name: &str, version: &str) -> publish::Entry {
    publish::Entry {
        name: name.into(),
        version: version.into(),
        noun: "crate".into(),
        label: "cargo".into(),
        argv: vec!["cargo".into(), "publish".into()],
    }
}

fn at(sha: &str, depth: usize) -> VersionCommit {
    VersionCommit::new(sha.into(), depth)
}

fn target(id: &str) -> MatrixTarget {
    MatrixTarget {
        id: id.into(),
        machine: id.into(),
        labels: vec![format!("{id}-runner")],
        os: "os".into(),
        arch: "arch".into(),
        triple: "triple".into(),
        asset: format!("demo-{id}.tar.gz"),
    }
}

fn finished(assets: &[&str]) -> ReleaseState {
    ReleaseState {
        tag: Some("a".repeat(40)),
        release: true,
        draft: false,
        immutable: false,
        assets: assets.iter().map(|name| (*name).to_owned()).collect(),
        stop: Record::Absent,
    }
}

fn draft(assets: &[&str]) -> ReleaseState {
    ReleaseState {
        draft: true,
        ..finished(assets)
    }
}

fn immutable(assets: &[&str]) -> ReleaseState {
    ReleaseState {
        immutable: true,
        ..finished(assets)
    }
}

fn incomplete(name: &str, version: &str, commit: VersionCommit) -> PackageState {
    state_of(
        &entry(name, version),
        commit,
        Registry::Missing,
        &ReleaseState::default(),
        &[],
        "v0.4.6",
        None,
    )
}

/// How a test upload's registry query answers.
#[derive(Clone, Copy)]
enum Answer {
    Listed,
    Unlisted,
    /// The query cannot run, so the lookup fails.
    Fails,
}

/// An upload named `name` whose query appends `name` to `dir/calls`, then
/// answers as `answer` specifies.
fn upload(dir: &Root<'_>, name: &str, answer: Answer) -> Upload {
    let reply = match answer {
        Answer::Listed => "echo 0.4.0",
        Answer::Unlisted | Answer::Fails => "exit 1",
    };
    let script = dir.file(
        format!("{name}.sh"),
        formatdoc! {r#"
            echo {name} >> "{calls}"
            {reply}
        "#, calls = dir.path().join("calls").display()},
    );
    let argv = match answer {
        Answer::Listed | Answer::Unlisted => {
            vec!["sh".to_owned(), script.display().to_string()]
        }
        Answer::Fails => vec![dir.path().join("no-such-query").display().to_string()],
    };
    Upload {
        name: name.into(),
        version: "0.4.0".into(),
        manifest: dir.path().join("Cargo.toml"),
        argv: vec!["true".into()],
        check: Check::Query {
            argv,
            dir: dir.path().to_path_buf(),
        },
        workspace_deps: Vec::new(),
        npm: None,
    }
}

fn calls(dir: &Path) -> String {
    fs::read_to_string(dir.join("calls")).unwrap_or_default()
}

/// A release whose Release is no draft has not started, so the answer
/// stops at the first unlisted upload and the rest are never asked.
#[test]
fn a_release_not_started_asks_up_to_its_first_unlisted_upload() {
    let suite = Suite::new("pending-not-started");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Listed),
        upload(&dir, "b", Answer::Unlisted),
        upload(&dir, "c", Answer::Listed),
    ];
    let listed = uploads_listed(&uploads, "crate", &ReleaseState::default(), PUBLIC, None).unwrap();
    assert!(!listed);
    assert_eq!(
        calls(dir.path()),
        indoc! {"
            a
            b
        "}
    );
}

/// A draft means a run started, so every upload is counted; one crate of
/// three live is partial, and their shared noun names them.
#[test]
fn some_crates_live_is_a_partial_release() {
    let suite = Suite::new("pending-partial");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Listed),
        upload(&dir, "b", Answer::Unlisted),
        upload(&dir, "c", Answer::Unlisted),
    ];
    let mut count = Count::default();
    let listed = uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
    assert!(!listed);
    let partial = count.partial("v0.4.0".into(), Record::Unreadable).unwrap();
    assert_eq!((partial.live, partial.total), (Some(1), 3));
    assert_eq!(partial.noun, "crates");
    assert_eq!(partial.stop, Record::Unreadable);
}

/// A lookup that fails after the first unlisted upload leaves the count
/// unknown, and the plan goes on: the release is incomplete either way.
#[test]
fn a_started_release_still_plans_when_a_later_lookup_fails() {
    let suite = Suite::new("pending-later-fail");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Listed),
        upload(&dir, "b", Answer::Unlisted),
        upload(&dir, "c", Answer::Fails),
    ];
    let mut count = Count::default();
    let listed = uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
    assert!(!listed);
    let partial = count.partial("v0.4.0".into(), Record::Absent).unwrap();
    assert_eq!((partial.live, partial.total), (None, 3));
}

/// A failed lookup does not stop the tag's later lookups, so a package
/// sharing the tag that is live still reads as listed.
#[test]
fn a_failed_lookup_leaves_later_packages_asked() {
    let suite = Suite::new("pending-failed-lookup");
    let dir = suite.scenario("uploads");
    let release = draft(&[]);
    let mut count = Count::default();
    let first = [
        upload(&dir, "a", Answer::Unlisted),
        upload(&dir, "b", Answer::Fails),
    ];
    assert!(!uploads_listed(&first, "crate", &release, PUBLIC, Some(&mut count)).unwrap());
    let second = [upload(&dir, "c", Answer::Listed)];
    assert!(uploads_listed(&second, "crate", &release, PUBLIC, Some(&mut count)).unwrap());
    assert_eq!(
        calls(dir.path()),
        indoc! {"
            a
            c
        "}
    );
    let partial = count.partial("v0.4.0".into(), Record::Absent).unwrap();
    assert_eq!((partial.live, partial.total), (None, 3));
}

/// An unknown count with no upload known to be live is not partial.
#[test]
fn an_unknown_count_with_nothing_live_is_not_partial() {
    let suite = Suite::new("pending-unknown-count");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Unlisted),
        upload(&dir, "b", Answer::Fails),
    ];
    let mut count = Count::default();
    uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
    assert!(count.partial("v0.4.0".into(), Record::Absent).is_none());
}

/// Before any upload is unlisted, a failed lookup still fails the plan.
#[test]
fn a_failed_first_lookup_fails_the_plan() {
    let suite = Suite::new("pending-first-fail");
    let dir = suite.scenario("uploads");
    let uploads = [upload(&dir, "a", Answer::Fails)];
    let mut count = Count::default();
    let error =
        uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"spawn driver command: No such file or directory (os error 2)"
    );
}

/// Mixed nouns under one tag read as packages.
#[test]
fn mixed_nouns_are_packages() {
    let suite = Suite::new("pending-mixed-nouns");
    let dir = suite.scenario("uploads");
    let mut count = Count::default();
    let release = draft(&[]);
    uploads_listed(
        &[upload(&dir, "a", Answer::Listed)],
        "crate",
        &release,
        PUBLIC,
        Some(&mut count),
    )
    .unwrap();
    uploads_listed(
        &[upload(&dir, "b", Answer::Unlisted)],
        "package",
        &release,
        PUBLIC,
        Some(&mut count),
    )
    .unwrap();
    let partial = count.partial("v1.0.0".into(), Record::Absent).unwrap();
    assert_eq!(partial.noun, "packages");
}

#[test]
fn none_or_every_upload_live_is_not_partial() {
    let suite = Suite::new("pending-none-or-all");
    for (index, answer) in [Answer::Listed, Answer::Unlisted].into_iter().enumerate() {
        let dir = suite.scenario(&format!("case-{index}"));
        let uploads = [upload(&dir, "a", answer), upload(&dir, "b", answer)];
        let mut count = Count::default();
        uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
        assert!(count.partial("v1.0.0".into(), Record::Absent).is_none());
    }
}

/// Two packages whose versions different commits set are one entry of the
/// plan, at HEAD.
#[test]
fn packages_bumped_at_different_commits_are_planned_at_head() {
    let pending = group(vec![
        incomplete("core", "0.3.1", at("head", 0)),
        incomplete("app", "0.2.1", at("head", 0)),
    ]);
    let shas: Vec<&str> = pending.commits.iter().map(|c| c.sha.as_str()).collect();
    assert_eq!(shas, ["head"]);
    let packages = &pending.at("head").unwrap().packages;
    assert_eq!(
        packages,
        &[
            Package {
                name: "core".into(),
                version: "0.3.1".into(),
                listed: false,
            },
            Package {
                name: "app".into(),
                version: "0.2.1".into(),
                listed: false,
            },
        ]
    );
}

#[test]
fn a_push_after_a_finished_release_is_nothing_to_release() {
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &finished(&["demo-darwin-arm64.tar.gz", "demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    assert!(group(vec![state]).is_empty());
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

fn ids(targets: &[MatrixTarget]) -> Vec<&str> {
    targets.iter().map(|target| target.id.as_str()).collect()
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

/// Every setting [`Assets::SETTINGS`] names is a field of the schema, so
/// none of them can be read as a target.
#[test]
fn the_asset_settings_match_the_schema() {
    let packed = indoc! {"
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
    let single = indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
        assets:
          binary: target/{triple}/release/{bin}
          linux-x64: {}
    "};
    let mut seen = Vec::new();
    for yaml in [packed, single] {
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
        seen.extend(
            Assets::SETTINGS
                .iter()
                .copied()
                .filter(|key| yaml.contains(&format!("  {key}:"))),
        );
    }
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

#[test]
fn a_registry_that_lacks_the_version_is_incomplete() {
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Missing,
        &finished(&[]),
        &[],
        "v0.4.6",
        None,
    );
    assert!(!group(vec![state]).is_empty());
}
