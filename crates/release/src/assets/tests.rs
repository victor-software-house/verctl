use std::collections::BTreeMap;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use anyhow::Result;
use indoc::indoc;
use verctl_core::config::{Attest, Config, MacosSigning};
use verctl_test_support::{Root, SnapshotScope, Suite};

use super::{STOCK_BUILD, STOCK_PREPARE, plan, strings};
use crate::packslip;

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

/// A root containing `config`'s plan and a prebuilt file that is not
/// executable, so a mode of `0755` in the tarball comes from `build`.
fn prebuilt_root<'suite>(
    suite: &'suite Suite,
    extra: &str,
) -> (Root<'suite>, super::AssetsPlan, PathBuf) {
    let config = with(extra).unwrap();
    let root = suite.scenario("prebuilt");
    write_cargo(&root, "1.2.3");
    let planned = plan(&config, root.path()).unwrap();
    let prebuilt = root.file("input-verctl", "binary");
    (root, planned, prebuilt)
}

fn listing(tarball: &Path) -> String {
    let output = Command::new("tar")
        .arg("tvzf")
        .arg(tarball)
        .output()
        .unwrap();
    assert!(output.status.success(), "tar tvzf {}", tarball.display());
    String::from_utf8(output.stdout).unwrap()
}

/// A build recipe that fails proves `prepare` and `build` never ran.
#[test]
fn a_prebuilt_binary_is_packed_without_a_build() {
    let suite = Suite::new("assets-prebuilt-pack");
    let (root, planned, prebuilt) = prebuilt_root(
        &suite,
        indoc::indoc! {r#"
            assets:
              build: ["false"]
              binary: out/{bin}
              linux-x64: {}
        "#},
    );
    let tarball = super::build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap();
    assert_eq!(tarball, root.path().join("verctl_1.2.3_linux_x64.tar.gz"));
    let listed = listing(&tarball);
    assert_eq!(listed.lines().count(), 1, "{listed}");
    assert!(listed.starts_with("-rwxr-xr-x"), "{listed}");
    assert!(listed.trim_end().ends_with(" verctl"), "{listed}");
    assert!(!root.path().join(".verctl-prebuilt-linux-x64").exists());
}

#[test]
fn a_prebuilt_binary_replaces_only_the_one_binary_pack() {
    let suite = Suite::new("assets-prebuilt-files");
    let (root, planned, prebuilt) = prebuilt_root(
        &suite,
        indoc::indoc! {r#"
            assets:
              build: ["false"]
              dir: out/{triple}
              files: [verctl, LICENSE]
              linux-x64: {}
        "#},
    );
    let err = super::build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @r#"target "linux-x64" packs files under dir, and --prebuilt-self replaces only the one-binary pack"#);
    assert!(!root.path().join("verctl_1.2.3_linux_x64.tar.gz").exists());
}

#[test]
fn a_missing_prebuilt_path_is_rejected() {
    let suite = Suite::new("assets-prebuilt-missing");
    let (root, planned, _) = prebuilt_root(
        &suite,
        indoc::indoc! {r#"
            assets:
              build: ["false"]
              binary: out/{bin}
              linux-x64: {}
        "#},
    );
    let missing = root.path().join("absent");
    let err = super::build(&planned, "linux-x64", root.path(), Some(&missing)).unwrap_err();
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{err:#}"), @"--prebuilt-self: <root>/absent is not a file");
}

fn extract(tarball: &Path, name: &str) -> String {
    let output = Command::new("tar")
        .arg("xzOf")
        .arg(tarball)
        .arg(name)
        .output()
        .unwrap();
    assert!(output.status.success(), "tar xzOf {}", tarball.display());
    String::from_utf8(output.stdout).unwrap()
}

/// The artifact a release run downloads is the glibc build of its runner,
/// so it packs for the glibc target of that runner and for no other. The
/// musl target of the same os and arch compiles with its own recipe.
#[test]
fn a_musl_target_ignores_a_glibc_prebuilt_and_compiles() {
    let suite = Suite::new("assets-musl-prebuilt");
    let root = suite.scenario("musl");
    write_cargo(&root, "1.2.3");
    let out = root.path().join("out");
    let config = with(&indoc::formatdoc! {r#"
        assets:
          binary: {out}/{{bin}}
          linux-x64: {{}}
          linux-x64-musl:
            runner: big
            os: linux
            arch: x64
            triple: x86_64-unknown-linux-musl
            tarball: "{{bin}}_{{version}}_linux_x64_musl.tar.gz"
            prepare: [mkdir, -p, "{out}"]
            build: [sh, -c, "printf compiled > {out}/verctl"]
    "#, out = out.display()})
    .unwrap();
    let planned = plan(&config, root.path()).unwrap();
    let prebuilt = root.file("input-verctl", "glibc");
    let glibc = "x86_64-unknown-linux-gnu";

    let for_glibc = super::prebuilt_for(&planned, "linux-x64", Some(&prebuilt), glibc).unwrap();
    assert_eq!(for_glibc, Some(prebuilt.as_path()));
    let tarball = super::build(&planned, "linux-x64", root.path(), for_glibc).unwrap();
    assert_eq!(extract(&tarball, "verctl"), "glibc");

    let for_musl = super::prebuilt_for(&planned, "linux-x64-musl", Some(&prebuilt), glibc).unwrap();
    assert_eq!(for_musl, None);
    let tarball = super::build(&planned, "linux-x64-musl", root.path(), for_musl).unwrap();
    assert_eq!(
        tarball,
        root.path().join("verctl_1.2.3_linux_x64_musl.tar.gz")
    );
    assert_eq!(extract(&tarball, "verctl"), "compiled");
}

/// Without `--prebuilt-self` every target compiles, and a target the plan
/// lacks fails, naming it.
#[test]
fn no_prebuilt_compiles_and_an_unknown_target_fails() {
    let suite = Suite::new("assets-prebuilt-unknown");
    let (_root, planned, prebuilt) = prebuilt_root(
        &suite,
        indoc::indoc! {r"
            assets:
              binary: out/{bin}
              linux-x64: {}
        "},
    );
    let none =
        super::prebuilt_for(&planned, "linux-x64", None, "x86_64-unknown-linux-gnu").unwrap();
    assert_eq!(none, None);
    let error = super::prebuilt_for(
        &planned,
        "absent",
        Some(&prebuilt),
        "x86_64-unknown-linux-gnu",
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("absent"), "{error:#}");
}

/// The running verctl packs itself only for a release of its own version,
/// so an earlier release's verctl never ships as the new tarball.
#[test]
fn own_build_packs_only_at_its_own_version() {
    let config = with(indoc::indoc! {r"
        assets:
          linux-x64: {}
    "})
    .unwrap();
    let suite = Suite::new("assets-own-build");
    let root = suite.scenario("own");
    write_cargo(&root, env!("CARGO_PKG_VERSION"));
    let planned = plan(&config, root.path()).unwrap();
    assert_eq!(
        super::own_build(&planned).unwrap(),
        env::current_exe().unwrap()
    );
    write_cargo(&root, "9.9.9");
    let planned = plan(&config, root.path()).unwrap();
    let text = format!("{:#}", super::own_build(&planned).unwrap_err());
    assert!(
        text.contains(&format!(
            "--prebuilt-self packs verctl {}, and the release is 9.9.9",
            env!("CARGO_PKG_VERSION")
        )),
        "{text}"
    );
}

/// `build.rs` exports the triple Cargo compiles for, which names a real
/// target: an arch, a vendor or os, and more.
#[test]
fn the_build_target_is_cargos_target_triple() {
    assert!(
        super::BUILD_TARGET.split('-').count() >= 3,
        "{}",
        super::BUILD_TARGET
    );
}

#[test]
fn two_targets_with_one_tarball_name_fail_the_load_naming_both() {
    let error = with(indoc::indoc! {r"
        assets:
          linux-x64: {}
          linux-x64-alt:
            runner: big
            os: linux
            arch: x64
            triple: x86_64-unknown-linux-gnu
    "})
    .expect_err("the default name is shared");
    let text = format!("{error:#}");
    assert!(
        text.contains(
            "assets.linux-x64 and assets.linux-x64-alt both write verctl_{version}_linux_x64.tar.gz: set `name` on one of them"
        ),
        "{text}"
    );
}

#[test]
fn a_tarball_template_gives_each_target_its_own_name() {
    let config = with(indoc::indoc! {r#"
        assets:
          darwin-arm64: {}
          linux-x64: {}
          linux-x64-musl:
            runner: big
            os: linux
            arch: x64
            triple: x86_64-unknown-linux-musl
            tarball: "{bin}_{version}_linux_x64_musl.tar.gz"
    "#})
    .unwrap();
    let plan = planned(&config, "1.2.3").unwrap();
    let names: Vec<&str> = plan
        .matrix
        .include
        .iter()
        .map(|row| row.asset.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "verctl_1.2.3_macos_arm64.tar.gz",
            "verctl_1.2.3_linux_x64.tar.gz",
            "verctl_1.2.3_linux_x64_musl.tar.gz",
        ]
    );
}

#[test]
fn a_tarball_template_is_a_plain_tar_gz_name_with_known_placeholders() {
    for (template, said) in [
        ("{bin}_{id}.tar.gz", "{bin}, {version}, {os}, {arch}"),
        ("{bin}.zip", ".tar.gz"),
        ("dist/{bin}.tar.gz", "one file name"),
    ] {
        let error = with(&indoc::formatdoc! {r#"
            assets:
              linux-x64:
                tarball: "{template}"
        "#})
        .expect_err(template);
        let text = format!("{error:#}");
        assert!(text.contains(said), "{template}: {text}");
    }
}

#[test]
fn a_packslip_adds_its_manifest_to_the_github_output() {
    let suite = Suite::new("assets-packslip-output");
    let root = suite.scenario("packslip");
    write_cargo(&root, "1.2.3");
    let config = with(indoc::indoc! {"
        assets:
          linux-x64: {}
        packslip: { manifest: .config/packslip.toml }
    "})
    .unwrap();
    let planned = plan(&config, root.path()).unwrap();
    let manifest = planned
        .packslip
        .as_ref()
        .and_then(|packslip| packslip.manifest.as_deref());
    assert!(
        manifest.is_some_and(|path| path.ends_with("/.config/packslip.toml")),
        "{:?}",
        planned.packslip
    );
    let out = root.path().join("out");
    super::write_github_output(&planned, &out).unwrap();
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(
        fs::read_to_string(&out).unwrap(),
        @r#"
        has_assets=true
        tag=v1.2.3
        matrix={"include":[{"id":"linux-x64","labels":["ubuntu-26.04"],"macos_signing":"none"}]}
        version=1.2.3
        packslip=<root>/.config/packslip.toml
        packslip-attest=true
        assets-attest=true
        "#
    );
    let none = self::planned(
        &with(indoc::indoc! {"
            assets:
              linux-x64: {}
        "})
        .unwrap(),
        "1.2.3",
    )
    .unwrap();
    assert_eq!(none.packslip, None);
}

#[test]
fn a_packslip_path_starts_at_the_checkout_root() {
    let manifest = Path::new(".config/packslip.toml");
    assert_eq!(
        super::from_checkout(Path::new("."), manifest),
        ".config/packslip.toml"
    );
    assert_eq!(
        super::from_checkout(Path::new("tools/cli"), manifest),
        "tools/cli/.config/packslip.toml"
    );
}

#[test]
fn a_packslip_without_a_target_fails_the_load() {
    let error = with(indoc::indoc! {"
        packslip: { manifest: .config/packslip.toml }
    "})
    .expect_err("no target");
    assert!(format!("{error:#}").contains("assets target"), "{error:#}");
}

fn recipe_of(config: &Config, id: &str) -> (Vec<String>, Vec<String>) {
    let plan = planned(config, "1.2.3").unwrap();
    let recipe = plan.recipes.get(id).unwrap().clone();
    (recipe.prepare, recipe.build)
}

#[test]
fn a_target_prepare_and_build_beat_the_shared_ones() {
    let config = with(indoc::indoc! {"
        assets:
          prepare: [shared-prepare]
          build: [shared-build]
          linux-x64:
            prepare: [mise, run, musl, '{triple}']
            build: [mise, run, build, '{triple}']
          darwin-arm64: {}
    "})
    .unwrap();
    assert_eq!(
        recipe_of(&config, "linux-x64"),
        (
            strings(&["mise", "run", "musl", "{triple}"]),
            strings(&["mise", "run", "build", "{triple}"])
        )
    );
    assert_eq!(
        recipe_of(&config, "darwin-arm64"),
        (strings(&["shared-prepare"]), strings(&["shared-build"]))
    );
}

#[test]
fn a_target_without_a_recipe_takes_the_shared_one_or_the_stock_one() {
    let shared = with(indoc::indoc! {"
        assets:
          build: [shared-build]
          linux-x64: {}
    "})
    .unwrap();
    assert_eq!(
        recipe_of(&shared, "linux-x64"),
        (Vec::new(), strings(&["shared-build"]))
    );
    let stock = with(indoc::indoc! {"
        assets:
          linux-x64: {}
    "})
    .unwrap();
    assert_eq!(
        recipe_of(&stock, "linux-x64"),
        (strings(STOCK_PREPARE), strings(STOCK_BUILD))
    );
}

#[test]
fn a_target_build_drops_the_stock_prepare() {
    let config = with(indoc::indoc! {"
        assets:
          linux-x64:
            build: [own-build]
    "})
    .unwrap();
    assert_eq!(
        recipe_of(&config, "linux-x64"),
        (Vec::new(), strings(&["own-build"]))
    );
}

#[test]
fn an_unknown_target_key_is_still_refused() {
    let error = with(indoc::indoc! {"
        assets:
          linux-x64:
            compile: [cargo]
    "})
    .expect_err("a typo'd recipe key must fail the load");
    assert!(format!("{error:#}").contains("compile"), "{error:#}");
}

/// A packslip with no manifest still signs: the plan names the mode and an
/// empty manifest.
#[test]
fn a_packslip_without_a_manifest_still_names_its_mode() {
    let config = with(indoc::indoc! {"
        assets:
          linux-x64: {}
        packslip: { attest: link }
    "})
    .unwrap();
    let plan = planned(&config, "1.2.3").unwrap();
    let suite = Suite::new("assets-packslip-no-manifest");
    let dir = suite.scenario("output");
    let out = dir.path().join("out");
    super::write_github_output(&plan, &out).unwrap();
    insta::assert_snapshot!(fs::read_to_string(&out).unwrap(), @r#"
    has_assets=true
    tag=v1.2.3
    matrix={"include":[{"id":"linux-x64","labels":["ubuntu-26.04"],"macos_signing":"none"}]}
    version=1.2.3
    packslip=
    packslip-attest=link
    assets-attest=link
    "#);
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

#[test]
fn raw_target_stages_file_without_tar_and_keeps_in_place_file_intact() {
    let config = with(indoc::indoc! {r#"
        assets:
          macos-pkg:
            runner: big
            format: raw
            build: ["true"]
            file: build/App.pkg
    "#})
    .unwrap();
    let suite = Suite::new("assets-raw-stage");
    let root = suite.scenario("raw");
    write_cargo(&root, "1.2.3");
    root.file("build/App.pkg", b"pkg-payload");

    let planned = plan(&config, root.path()).unwrap();
    let staged = super::build(&planned, "macos-pkg", root.path(), None).unwrap();
    assert_eq!(staged, root.path().join("App.pkg"));
    assert_eq!(fs::read(&staged).unwrap(), b"pkg-payload");

    let in_place = with(indoc::indoc! {r#"
        assets:
          macos-pkg:
            runner: big
            format: raw
            build: ["true"]
            file: App.pkg
    "#})
    .unwrap();
    let in_place_plan = plan(&in_place, root.path()).unwrap();
    let kept = super::build(&in_place_plan, "macos-pkg", root.path(), None).unwrap();
    assert_eq!(kept, root.path().join("App.pkg"));
    assert_eq!(fs::read(&kept).unwrap(), b"pkg-payload");
}

#[test]
fn raw_target_rejects_missing_file() {
    let config = with(indoc::indoc! {r#"
        assets:
          macos-pkg:
            runner: big
            format: raw
            build: ["true"]
            file: build/App.pkg
    "#})
    .unwrap();
    let suite = Suite::new("assets-raw-missing");
    let root = suite.scenario("missing");
    write_cargo(&root, "1.2.3");
    let planned = plan(&config, root.path()).unwrap();

    let missing = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{missing:#}"), @"assets.macos-pkg.file: <root>/build/App.pkg is missing after the build");
}

#[test]
fn raw_target_rejects_source_or_destination_symlinks() {
    let config = with(indoc::indoc! {r#"
        assets:
          macos-pkg:
            runner: big
            format: raw
            build: ["true"]
            file: build/App.pkg
    "#})
    .unwrap();
    let suite = Suite::new("assets-raw-symlinks");
    let root = suite.scenario("raw");
    write_cargo(&root, "1.2.3");
    let planned = plan(&config, root.path()).unwrap();

    let outside = suite.scenario("outside");
    let secret = outside.file("secret.pkg", b"outside");
    root.dir("build");
    symlink(&secret, root.path().join("build/App.pkg")).unwrap();

    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .path(outside.path(), "<outside>")
        .bind_to_scope();
    let src_link = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
    insta::assert_snapshot!(format!("{src_link:#}"), @"assets.macos-pkg.file: <root>/build/App.pkg is a symlink; raw targets accept only a regular file");

    root.remove("build/App.pkg");
    root.file("build/App.pkg", b"legit");
    symlink(&secret, root.path().join("App.pkg")).unwrap();

    let dest_link = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
    insta::assert_snapshot!(format!("{dest_link:#}"), @"destination <root>/App.pkg is a symlink; refusing to stage raw asset");
    assert_eq!(fs::read(&secret).unwrap(), b"outside");
}

#[test]
fn zip_target_packs_zip_archive_with_executable_bits() {
    let config = with(indoc::indoc! {r#"
        assets:
          build: ["true"]
          binary: out/{bin}
          darwin-arm64:
            format: zip
    "#})
    .unwrap();
    let suite = Suite::new("assets-zip-target");
    let root = suite.scenario("zip");
    write_cargo(&root, "1.2.3");
    let bin = root.file(
        "out/verctl",
        indoc::indoc! {"
            #!/bin/sh
            echo zip
        "},
    );
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

    let planned = plan(&config, root.path()).unwrap();
    let archive = super::build(&planned, "darwin-arm64", root.path(), None).unwrap();
    assert_eq!(archive, root.path().join("verctl_1.2.3_macos_arm64.zip"));
    let bytes = fs::read(&archive).unwrap();
    assert_eq!(&bytes[..4], b"PK\x03\x04");
}

#[test]
fn external_target_omits_matrix_row_and_refuses_release_asset_build() {
    let config = with(indoc::indoc! {"
        assets:
          linux-x64: {}
          macos-pkg:
            format: raw
            external: true
            name: App.pkg
    "})
    .unwrap();
    let suite = Suite::new("assets-external-target");
    let root = suite.scenario("external");
    write_cargo(&root, "1.2.3");
    let planned = plan(&config, root.path()).unwrap();
    assert!(planned.is_external("macos-pkg"));
    assert!(!planned.is_external("linux-x64"));

    let out = root.path().join("out");
    super::write_github_output(&planned, &out).unwrap();
    insta::assert_snapshot!(
        fs::read_to_string(&out).unwrap(),
        @r#"
        has_assets=true
        tag=v1.2.3
        matrix={"include":[{"id":"linux-x64","labels":["ubuntu-26.04"],"macos_signing":"none"}]}
        version=1.2.3
        packslip=
        packslip-attest=
        assets-attest=
        "#
    );

    let external_only = with(indoc::indoc! {"
        assets:
          macos-pkg:
            format: raw
            external: true
            name: App.pkg
    "})
    .unwrap();
    let ext_plan = plan(&external_only, root.path()).unwrap();
    let ext_out = root.path().join("ext-out");
    super::write_github_output(&ext_plan, &ext_out).unwrap();
    insta::assert_snapshot!(
        fs::read_to_string(&ext_out).unwrap(),
        @r#"
        has_assets=false
        tag=v1.2.3
        matrix={"include":[]}
        version=1.2.3
        packslip=
        packslip-attest=
        assets-attest=
        "#
    );

    let err = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @r#"target "macos-pkg" is external; build it in its own job and pass it to `verctl release --assets-dir`"#);
}

#[test]
fn macos_signing_archive_aborts_before_packing_when_notary_env_is_missing() {
    let config = with(indoc::indoc! {r#"
        assets:
          darwin-arm64:
            macos_signing: app
            build: ["true"]
            prepare: []
    "#})
    .unwrap();
    let suite = Suite::new("assets-macos-signing");
    let root = suite.scenario("missing-notary");
    write_cargo(&root, "1.2.3");
    let bin = root.file("target/aarch64-apple-darwin/release/verctl", "binary");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

    let planned = plan(&config, root.path()).unwrap();
    assert_eq!(planned.macos_signing_of("darwin-arm64"), MacosSigning::App);
    let err = super::build(&planned, "darwin-arm64", root.path(), None).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("NOTARY_KEY_PATH"), "{msg}");
    assert!(!root.path().join("verctl_1.2.3_macos_arm64.tar.gz").exists());
}

#[test]
fn multi_file_raw_target_runs_build_once_and_stages_every_output() {
    let suite = Suite::new("assets-multi-raw");
    let root = suite.scenario("multi");
    write_cargo(&root, "1.2.3");
    let counter = root.path().join("build-count");
    let build_script = root.file(
        "build-bundle.sh",
        indoc::formatdoc! {r#"
            #!/bin/sh
            set -eu
            printf 'x' >> "{counter}"
            mkdir -p "{root}/build"
            printf 'pkg' > "{root}/build/demo.pkg"
            printf 'app' > "{root}/build/Demo.app.zip"
            printf 'cfg' > "{root}/build/demo.mobileconfig"
        "#, counter = counter.display(), root = root.path().display()},
    );
    fs::set_permissions(&build_script, fs::Permissions::from_mode(0o755)).unwrap();

    let config = with(&indoc::formatdoc! {r#"
        assets:
          attest: true
          macos-bundle:
            runner: macos15
            os: darwin
            arch: arm64
            format: raw
            prepare: []
            build: ["{script}"]
            outputs:
              - file: build/demo.pkg
              - file: build/Demo.app.zip
                name: Demo-{{version}}.app.zip
              - file: build/demo.mobileconfig
    "#, script = build_script.display()})
    .unwrap();
    let planned = plan(&config, root.path()).unwrap();
    assert_eq!(
        planned.outputs_of("macos-bundle"),
        ["demo.pkg", "Demo-1.2.3.app.zip", "demo.mobileconfig"]
    );
    assert_eq!(planned.attest_mode(), Some(Attest::True));

    let out = root.path().join("out");
    super::write_github_output(&planned, &out).unwrap();
    insta::assert_snapshot!(fs::read_to_string(&out).unwrap(), @r#"
    has_assets=true
    tag=v1.2.3
    matrix={"include":[{"id":"macos-bundle","labels":["macos-15"],"macos_signing":"none"}]}
    version=1.2.3
    packslip=
    packslip-attest=
    assets-attest=true
    "#);

    let packslip_items = packslip::declared(&config, &planned);
    let packslip_names: Vec<&str> = packslip_items
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(
        packslip_names,
        ["demo.pkg", "Demo-1.2.3.app.zip", "demo.mobileconfig"]
    );

    let staged = super::build_all(&planned, "macos-bundle", root.path(), None).unwrap();
    assert_eq!(staged.len(), 3);
    assert_eq!(fs::read_to_string(&counter).unwrap(), "x");
    assert_eq!(
        fs::read_to_string(root.path().join("demo.pkg")).unwrap(),
        "pkg"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("Demo-1.2.3.app.zip")).unwrap(),
        "app"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("demo.mobileconfig")).unwrap(),
        "cfg"
    );
}

#[test]
fn plan_derives_macos_package_outputs_and_packslip_declared() {
    let suite = Suite::new("assets-macos-plan");
    let root = suite.scenario("macos");
    write_cargo(&root, "1.2.3");
    let config = with(indoc! {"
        assets:
          attest: true
          macos-bundle:
            runner: macos15
            os: darwin
            arch: arm64
            format: raw
            macos_signing: installer
            macos:
              xcode:
                project: Demo.xcodeproj
                scheme: Demo
                bundle_id: com.example.demo
              pkg:
                identifier: com.example.demo.pkg
              mobileconfig:
                display_name: Demo Background Item
    "})
    .unwrap();
    let planned = plan(&config, root.path()).unwrap();
    assert!(planned.macos_package_of("macos-bundle").is_some());
    assert_eq!(
        planned.outputs_of("macos-bundle"),
        ["Demo.pkg", "Demo.app.zip", "demo.mobileconfig"]
    );
    let packslip_names: Vec<String> = packslip::declared(&config, &planned)
        .into_iter()
        .map(|item| item.name)
        .collect();
    assert_eq!(
        packslip_names,
        ["Demo.pkg", "Demo.app.zip", "demo.mobileconfig"]
    );
}
