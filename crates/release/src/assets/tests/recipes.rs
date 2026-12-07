use std::fs;
use std::path::Path;

use indoc::formatdoc;
use rstest::rstest;
use verctl_core::config::Config;
use verctl_test_support::{SnapshotScope, Suite};

use super::super::{STOCK_BUILD, STOCK_PREPARE, plan, strings, write_github_output};
use super::{planned, with, write_cargo};

fn recipe_of(config: &Config, id: &str) -> (Vec<String>, Vec<String>) {
    let plan = planned(config, "1.2.3").unwrap();
    let recipe = plan.recipes.get(id).unwrap().clone();
    (recipe.prepare, recipe.build)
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

#[rstest]
#[case::unknown_placeholder("{bin}_{id}.tar.gz", "{bin}, {version}, {os}, {arch}")]
#[case::wrong_extension("{bin}.zip", ".tar.gz")]
#[case::directory_prefix("dist/{bin}.tar.gz", "one file name")]
fn a_tarball_template_is_a_plain_tar_gz_name_with_known_placeholders(
    #[case] template: &str,
    #[case] said: &str,
) {
    let error = with(&formatdoc! {r#"
        assets:
          linux-x64:
            tarball: "{template}"
    "#})
    .expect_err(template);
    let text = format!("{error:#}");
    assert!(text.contains(said), "{template}: {text}");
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
    write_github_output(&planned, &out).unwrap();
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
    write_github_output(&plan, &out).unwrap();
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
