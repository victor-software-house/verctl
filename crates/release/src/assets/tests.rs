mod packaging;
mod prebuilt_and_recipes;

use std::collections::BTreeMap;
use std::fs;

use anyhow::Result;
use indoc::indoc;
use verctl_core::config::Config;
use verctl_test_support::{Root, SnapshotScope, Suite};

use super::{plan, strings};

/// `text` with every line indented by `spaces`, so a block written at the
/// left margin can sit under a key.
fn indented(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    text.lines()
        .map(|line| [pad.as_str(), line, "\n"].concat())
        .collect()
}

fn load(yaml: &str) -> Result<Config> {
    Config::parse(yaml)
}

const REGISTRY: &str = indoc::indoc! {"
    packages:
      - name: verctl
        path: Cargo.toml

    runners:
      big:
        labels: [self-hosted, linux, x64]
      macos15:
        labels: [macos-15]
      arm:
        labels: [ubuntu-26.04-arm]
"};

fn with(extra: &str) -> Result<Config> {
    load(&format!("{REGISTRY}{extra}"))
}

fn write_cargo(root: &Root<'_>, version: &str) {
    root.file(
        "Cargo.toml",
        indoc::formatdoc! {r#"
            [package]
            version = "{version}"
        "#},
    );
}

fn planned(config: &Config, version: &str) -> Result<super::AssetsPlan> {
    let suite = Suite::new("assets-plan");
    let root = suite.scenario("plan");
    write_cargo(&root, version);
    plan(config, root.path())
}

/// The format `sha256sum --check` reads: digest, two spaces, file name.
#[test]
fn a_checksum_line_is_what_sha256sum_reads() {
    assert_eq!(
        super::checksum_line("abc123", "lib-1.0.0-linux-x64.tar.gz"),
        "abc123  lib-1.0.0-linux-x64.tar.gz\n"
    );
}

#[test]
fn omitted_assets_means_no_native_jobs() {
    let config = load(indoc::indoc! {"
        packages:
          - name: ctl-core
            path: Cargo.toml
    "})
    .unwrap();
    let plan = planned(&config, "0.0.1").unwrap();
    assert!(!plan.has_assets);
    assert_eq!(plan.matrix.include.len(), 0);
    assert_eq!(plan.tag, "v0.0.1");
}

#[test]
fn assets_tag_follows_the_declared_template() {
    let config = load(indoc::indoc! {r#"
        packages:
          - name: ctl-core
            path: Cargo.toml
        tags:
          template: "{name}@{version}"
        assets:
          linux-x64: {}
    "#})
    .unwrap();
    let plan = planned(&config, "0.0.1").unwrap();
    assert_eq!(plan.tag, "ctl-core@0.0.1");
}

#[test]
fn a_built_in_target_needs_only_its_name() {
    let config = with(indoc! {"
        assets:
          linux-x64: {}
    "})
    .unwrap();
    let plan = planned(&config, "1.2.3").unwrap();
    assert!(plan.has_assets);
    assert_eq!(plan.matrix.include.len(), 1);
    assert_eq!(plan.matrix.include[0].id, "linux-x64");
    assert_eq!(plan.matrix.include[0].labels, ["ubuntu-26.04"]);
    assert_eq!(
        plan.matrix.include[0].asset,
        "verctl_1.2.3_linux_x64.tar.gz"
    );
}

#[test]
fn a_declared_machine_beats_the_built_in_one() {
    let config = with(indoc::indoc! {"
        assets:
          darwin-arm64:
            runner: macos15
    "})
    .unwrap();
    let plan = planned(&config, "0.0.1").unwrap();
    assert_eq!(plan.matrix.include[0].labels, ["macos-15"]);
    assert_eq!(plan.matrix.include[0].machine, "macos15");
    assert_eq!(plan.matrix.include[0].triple, "aarch64-apple-darwin");
}

#[test]
fn a_multi_label_machine_reaches_the_matrix_whole() {
    let config = with(indoc::indoc! {"
        assets:
          linux-x64:
            runner: big
    "})
    .unwrap();
    let plan = planned(&config, "0.0.1").unwrap();
    assert_eq!(
        plan.matrix.include[0].labels,
        ["self-hosted", "linux", "x64"]
    );
}

#[test]
fn a_user_defined_target_needs_the_whole_record() {
    let config = with(indoc::indoc! {"
        assets:
          linux-arm64:
            runner: arm
            os: linux
            arch: arm64
            triple: aarch64-unknown-linux-gnu
    "})
    .unwrap();
    let plan = planned(&config, "0.0.2").unwrap();
    assert_eq!(plan.matrix.include[0].triple, "aarch64-unknown-linux-gnu");
    assert_eq!(plan.matrix.include[0].labels, ["ubuntu-26.04-arm"]);
    assert_eq!(
        plan.matrix.include[0].asset,
        "verctl_0.0.2_linux_arm64.tar.gz"
    );
}

#[test]
fn a_partial_unknown_target_no_longer_builds_an_empty_triple() {
    let config = with(indoc::indoc! {"
        assets:
          freebsd-x64:
            runner: arm
    "})
    .unwrap();
    let err = planned(&config, "0.0.1").unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @r#"unknown asset target "freebsd-x64" needs runner, os, arch, triple (or use darwin-arm64, linux-x64, linux-arm64, linux-x64-musl, linux-arm64-musl)"#);
}

#[test]
fn an_unknown_target_alone_names_the_built_ins() {
    let config = with(indoc! {"
        assets:
          windows-x64: {}
    "})
    .unwrap();
    let err = planned(&config, "0.0.1").unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @r#"unknown asset target "windows-x64" needs runner, os, arch, triple (or use darwin-arm64, linux-x64, linux-arm64, linux-x64-musl, linux-arm64-musl)"#);
}

#[test]
fn built_in_linux_arm64_and_musl_targets_need_no_extra_fields() {
    let config = with(indoc::indoc! {"
        assets:
          bin: verctl
          darwin-arm64: {}
          linux-x64: {}
          linux-arm64: {}
          linux-x64-musl: {}
          linux-arm64-musl: {}
    "})
    .unwrap();
    let plan = planned(&config, "1.2.3").unwrap();
    let rows: Vec<(&str, Vec<&str>, &str, &str)> = plan
        .matrix
        .include
        .iter()
        .map(|row| {
            (
                row.id.as_str(),
                row.labels.iter().map(String::as_str).collect(),
                row.triple.as_str(),
                row.asset.as_str(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                "darwin-arm64",
                vec!["xcode-27"],
                "aarch64-apple-darwin",
                "verctl_1.2.3_macos_arm64.tar.gz",
            ),
            (
                "linux-arm64",
                vec!["ubuntu-26.04-arm"],
                "aarch64-unknown-linux-gnu",
                "verctl_1.2.3_linux_arm64.tar.gz",
            ),
            (
                "linux-arm64-musl",
                vec!["ubuntu-26.04-arm"],
                "aarch64-unknown-linux-musl",
                "verctl_1.2.3_linux_arm64_musl.tar.gz",
            ),
            (
                "linux-x64",
                vec!["ubuntu-26.04"],
                "x86_64-unknown-linux-gnu",
                "verctl_1.2.3_linux_x64.tar.gz",
            ),
            (
                "linux-x64-musl",
                vec!["ubuntu-26.04"],
                "x86_64-unknown-linux-musl",
                "verctl_1.2.3_linux_x64_musl.tar.gz",
            ),
        ]
    );
}

#[test]
fn built_in_musl_zip_uses_musl_zip_default() {
    let config = with(indoc::indoc! {"
        assets:
          bin: verctl
          linux-x64-musl:
            format: zip
    "})
    .unwrap();
    let plan = planned(&config, "1.2.3").unwrap();
    assert_eq!(
        plan.matrix.include[0].asset,
        "verctl_1.2.3_linux_x64_musl.zip"
    );
}

#[test]
fn explicit_triple_musl_target_keeps_non_musl_default_archive_name() {
    let config = with(indoc::indoc! {"
        assets:
          bin: verctl
          linux-x64-musl:
            runner: big
            os: linux
            arch: x64
            triple: x86_64-unknown-linux-musl
    "})
    .unwrap();
    let plan = planned(&config, "1.2.3").unwrap();
    assert_eq!(
        plan.matrix.include[0].asset,
        "verctl_1.2.3_linux_x64.tar.gz"
    );
}

#[test]
fn an_undeclared_machine_is_rejected() {
    let config = with(indoc::indoc! {"
        assets:
          linux-x64:
            runner: nope
    "})
    .unwrap();
    let err = planned(&config, "0.0.1").unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @r#"asset target "linux-x64": machine "nope" is not declared in runners (declared: arm, big, macos15)"#);
}

#[test]
fn a_target_takes_no_runners_list() {
    let err = Config::parse(&format!(
        "{REGISTRY}{}",
        indoc::indoc! {"
            assets:
              linux-x64:
                runners: [big]
        "}
    ))
    .unwrap_err();
    assert!(format!("{err:#}").contains("runners"), "{err:#}");
}

#[test]
fn two_targets_and_the_shared_recipe() {
    let config = with(indoc::indoc! {"
        assets:
          bin: verctl
          darwin-arm64: {}
          linux-x64: {}
    "})
    .unwrap();
    let plan = planned(&config, "0.0.1").unwrap();
    assert_eq!(
        plan.matrix
            .include
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["darwin-arm64", "linux-x64"]
    );
    assert_eq!(
        plan.matrix.include[0].asset,
        "verctl_0.0.1_macos_arm64.tar.gz"
    );
    assert_eq!(plan.matrix.include[0].labels, ["xcode-27"]);
}

/// A target's own `files` replace the shared list for that target alone.
#[test]
fn a_target_packs_its_own_files() {
    let config = with(indoc::indoc! {"
        assets:
          dir: out/{triple}
          files: [bench, proof]
          darwin-arm64:
            files: [proof]
          linux-x64: {}
    "})
    .unwrap();
    let plan = planned(&config, "0.0.1").unwrap();
    let files = |dir: &str, files: &[&str], list: &str| super::Pack::Files {
        dir: dir.to_owned(),
        files: strings(files),
        list: list.to_owned(),
    };
    assert_eq!(
        plan.packs,
        BTreeMap::from([
            (
                "darwin-arm64".to_owned(),
                files("out/{triple}", &["proof"], "assets.darwin-arm64.files"),
            ),
            (
                "linux-x64".to_owned(),
                files("out/{triple}", &["bench", "proof"], "assets.files"),
            ),
        ])
    );
}

#[test]
fn github_matrix_is_only_id_and_labels() {
    let config = with(indoc::indoc! {"
        assets:
          linux-x64: {}
          darwin-arm64: {}
    "})
    .unwrap();
    let suite = Suite::new("assets-github-matrix");
    let root = suite.scenario("matrix");
    write_cargo(&root, "0.0.1");
    let plan = plan(&config, root.path()).unwrap();
    let out = root.path().join("out");
    super::write_github_output(&plan, &out).unwrap();
    let text = fs::read_to_string(&out).unwrap();
    let matrix_line = text
        .lines()
        .find(|line| line.starts_with("matrix="))
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(matrix_line.trim_start_matches("matrix=")).unwrap();
    let first = &json["include"][0];
    assert_eq!(first["id"], "darwin-arm64");
    assert_eq!(first["labels"][0], "xcode-27");
    assert!(first.get("triple").is_none(), "{first}");
    assert!(first.get("asset").is_none(), "{first}");
    assert!(first.get("machine").is_none(), "{first}");
    assert!(text.contains("has_assets=true\n"), "{text}");
}

#[test]
fn github_output_is_one_assignment_per_line() {
    let config = load(indoc::indoc! {"
        packages:
          - name: verctl
            path: Cargo.toml
    "})
    .unwrap();
    let suite = Suite::new("assets-github-output");
    let root = suite.scenario("output");
    write_cargo(&root, "0.0.1");
    let plan = plan(&config, root.path()).unwrap();
    let out = root.path().join("out");
    super::write_github_output(&plan, &out).unwrap();
    insta::assert_snapshot!(
        fs::read_to_string(&out).unwrap(),
        @r#"
        has_assets=false
        tag=v0.0.1
        matrix={"include":[]}
        version=0.0.1
        packslip=
        packslip-attest=
        assets-attest=
        "#
    );
}

/// Each refusal names the entry's path and what is wrong with it.
#[test]
fn a_generated_path_that_leaves_the_tarball_fails_the_load() {
    let mut lines = Vec::new();
    for path in [
        "../share/x.kdl",
        "share/../../x",
        "/etc/x",
        "-x/y.kdl",
        "share/--help",
        "share/",
        "",
        ".",
        "share\\x.kdl",
        "share/caf\u{e9}.kdl",
        "share/{version}.kdl",
    ] {
        let error = with(&indoc::formatdoc! {r"
            assets:
              generated:
                - path: '{path}'
                  run: [spec]
              linux-x64: {{}}
        "})
        .expect_err(path);
        lines.push(format!("{path:?}: {error:#}"));
    }
    let _guard = SnapshotScope::new()
        .description("rejected `assets.generated[*].path` values")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("invalid_generated_paths", lines.join("\n"));
}

/// A path that equals, contains, or sits under another one, or replaces
/// the binary, however it is spelled, fails the load.
#[test]
fn generated_paths_name_distinct_files() {
    let mut lines = Vec::new();
    for paths in [
        &["share/a.kdl", "./share//a.kdl"][..],
        &["share/a.kdl", "Share/A.kdl"][..],
        &["share", "share/a.kdl"][..],
        &["share/a.kdl", "share"][..],
        &["./demo"][..],
        &["Demo"][..],
        &["demo/x"][..],
    ] {
        let listed: String = paths
            .iter()
            .map(|path| {
                indented(
                    &indoc::formatdoc! {"
                        - path: {path}
                          run: [spec]
                    "},
                    4,
                )
            })
            .collect();
        let error = with(&indoc::formatdoc! {"
            assets:
              bin: demo
              generated:
            {listed}  linux-x64: {{}}
        "})
        .expect_err(&listed);
        lines.push(format!("{paths:?}: {error:#}"));
    }
    insta::assert_snapshot!(lines.join("\n"), @r#"
    ["share/a.kdl", "./share//a.kdl"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "./share//a.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["share/a.kdl", "Share/A.kdl"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "Share/A.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["share", "share/a.kdl"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "share/a.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["share/a.kdl", "share"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "share" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["./demo"]: .config/ver.yaml:15:5: assets.generated: assets.generated[0].path "./demo" (target linux-x64) would replace "demo", which the tarball already packs
    ["Demo"]: .config/ver.yaml:15:5: assets.generated: assets.generated[0].path "Demo" (target linux-x64) would replace "demo", which the tarball already packs
    ["demo/x"]: .config/ver.yaml:15:5: assets.generated: assets.generated[0].path "demo/x" (target linux-x64) would replace "demo", which the tarball already packs
    "#);
}

/// A path with `{id}` names a file per target, so two targets that share
/// a directory never meet, and a packed file elsewhere is no conflict.
#[test]
fn a_generated_path_is_checked_for_each_target() {
    let config = with(indoc::indoc! {"
        assets:
          bin: demo
          generated:
            - path: share/usage/{bin}.kdl
              run: ['{binary}', --usage-spec]
            - path: share/{id}.txt
              run: [spec]
          darwin-arm64: {}
          linux-x64: {}
    "})
    .unwrap();
    assert_eq!(config.assets.expect("assets").generated.len(), 2);
}

/// The files a target packs under `dir` count as packed, after the
/// placeholders of that target expand.
#[test]
fn a_generated_path_may_not_replace_a_listed_file() {
    let error = with(indoc::indoc! {"
        assets:
          dir: out/{triple}
          files: [demo, LICENSE]
          generated:
            - path: license
              run: [spec]
          linux-x64: {}
    "})
    .expect_err("license is LICENSE");
    insta::assert_snapshot!(format!("{error:#}"), @r#".config/ver.yaml:16:5: assets.generated: assets.generated[0].path "license" (target linux-x64) would replace "LICENSE", which the tarball already packs"#);
}
