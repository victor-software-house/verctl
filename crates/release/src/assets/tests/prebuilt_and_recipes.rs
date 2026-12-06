use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use indoc::indoc;
use verctl_core::config::Config;
use verctl_test_support::{Root, SnapshotScope, Suite};

use super::super::{STOCK_BUILD, STOCK_PREPARE, plan};
use super::{super as parent, planned, with, write_cargo};

/// A root containing `config`'s plan and a prebuilt file that is not
/// executable, so a mode of `0755` in the tarball comes from `build`.
fn prebuilt_root<'suite>(
    suite: &'suite Suite,
    extra: &str,
) -> (Root<'suite>, parent::AssetsPlan, PathBuf) {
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
    let tarball = parent::build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap();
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
    let err = parent::build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap_err();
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
    let err = parent::build(&planned, "linux-x64", root.path(), Some(&missing)).unwrap_err();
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

    let for_glibc = parent::prebuilt_for(&planned, "linux-x64", Some(&prebuilt), glibc).unwrap();
    assert_eq!(for_glibc, Some(prebuilt.as_path()));
    let tarball = parent::build(&planned, "linux-x64", root.path(), for_glibc).unwrap();
    assert_eq!(extract(&tarball, "verctl"), "glibc");

    let for_musl =
        parent::prebuilt_for(&planned, "linux-x64-musl", Some(&prebuilt), glibc).unwrap();
    assert_eq!(for_musl, None);
    let tarball = parent::build(&planned, "linux-x64-musl", root.path(), for_musl).unwrap();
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
        parent::prebuilt_for(&planned, "linux-x64", None, "x86_64-unknown-linux-gnu").unwrap();
    assert_eq!(none, None);
    let error = parent::prebuilt_for(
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
        parent::own_build(&planned).unwrap(),
        env::current_exe().unwrap()
    );
    write_cargo(&root, "9.9.9");
    let planned = plan(&config, root.path()).unwrap();
    let text = format!("{:#}", parent::own_build(&planned).unwrap_err());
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
        parent::BUILD_TARGET.split('-').count() >= 3,
        "{}",
        parent::BUILD_TARGET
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
    parent::write_github_output(&planned, &out).unwrap();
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
        parent::from_checkout(Path::new("."), manifest),
        ".config/packslip.toml"
    );
    assert_eq!(
        parent::from_checkout(Path::new("tools/cli"), manifest),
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
    parent::write_github_output(&plan, &out).unwrap();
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
