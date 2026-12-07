use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use verctl_test_support::{Root, SnapshotScope, Suite};

use super::super::{AssetsPlan, BUILD_TARGET, build, own_build, plan, prebuilt_for};
use super::{with, write_cargo};

/// A root containing `config`'s plan and a prebuilt file that is not
/// executable, so a mode of `0755` in the tarball comes from `build`.
fn prebuilt_root<'suite>(suite: &'suite Suite, extra: &str) -> (Root<'suite>, AssetsPlan, PathBuf) {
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
    let tarball = build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap();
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
    let err = build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap_err();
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
    let err = build(&planned, "linux-x64", root.path(), Some(&missing)).unwrap_err();
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{err:#}"), @"--prebuilt-self: <root>/absent is not a file");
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

    let for_glibc = prebuilt_for(&planned, "linux-x64", Some(&prebuilt), glibc).unwrap();
    assert_eq!(for_glibc, Some(prebuilt.as_path()));
    let tarball = build(&planned, "linux-x64", root.path(), for_glibc).unwrap();
    assert_eq!(extract(&tarball, "verctl"), "glibc");

    let for_musl = prebuilt_for(&planned, "linux-x64-musl", Some(&prebuilt), glibc).unwrap();
    assert_eq!(for_musl, None);
    let tarball = build(&planned, "linux-x64-musl", root.path(), for_musl).unwrap();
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
    let none = prebuilt_for(&planned, "linux-x64", None, "x86_64-unknown-linux-gnu").unwrap();
    assert_eq!(none, None);
    let error = prebuilt_for(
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
    assert_eq!(own_build(&planned).unwrap(), env::current_exe().unwrap());
    write_cargo(&root, "9.9.9");
    let planned = plan(&config, root.path()).unwrap();
    let text = format!("{:#}", own_build(&planned).unwrap_err());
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
    assert!(BUILD_TARGET.split('-').count() >= 3, "{}", BUILD_TARGET);
}
