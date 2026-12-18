use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::time::Duration;

use indoc::indoc;
use verctl_core::config::{Attest, MacosSigning};
use verctl_test_support::{SnapshotScope, Suite};

use super::super::{BUILD_TIMEOUT, build, build_all, plan, write_github_output};
use super::{with, write_cargo};
use crate::packslip;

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
    let staged = build(&planned, "macos-pkg", root.path(), None).unwrap();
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
    let kept = build(&in_place_plan, "macos-pkg", root.path(), None).unwrap();
    assert_eq!(kept, root.path().join("App.pkg"));
    assert_eq!(fs::read(&kept).unwrap(), b"pkg-payload");
}

/// A target's `env` reaches its `prepare` and `build` and no other target's
/// commands, and the plan stores its step and job limits.
#[test]
fn a_raw_target_env_reaches_only_its_own_commands() {
    let suite = Suite::new("assets-raw-env");
    let root = suite.scenario("raw");
    write_cargo(&root, "1.2.3");
    root.dir("build");
    let build_dir = root.path().join("build");
    let config = with(&indoc::formatdoc! {r#"
        assets:
          linux-pkg:
            runner: big
            format: raw
            build: [sh, -c, 'printf "[%s]" "$TOOL_HOME" > "$0/Other.pkg"', "{dir}"]
            file: build/Other.pkg
          macos-pkg:
            runner: big
            format: raw
            timeout_minutes: 40
            env:
              TOOL_HOME: /opt/tool
            prepare: [sh, -c, 'printf "[%s]" "$TOOL_HOME" > "$0/prepare.txt"', "{dir}"]
            build: [sh, -c, 'printf "[%s]" "$TOOL_HOME" > "$0/App.pkg"', "{dir}"]
            file: build/App.pkg
    "#, dir = build_dir.display()})
    .unwrap();

    let planned = plan(&config, root.path()).unwrap();
    assert_eq!(planned.step_limit_of("macos-pkg"), Duration::from_mins(40));
    assert_eq!(planned.step_limit_of("linux-pkg"), BUILD_TIMEOUT);
    assert_eq!(planned.job_timeout_minutes_of("macos-pkg"), 190);
    assert_eq!(planned.job_timeout_minutes_of("linux-pkg"), 90);

    let staged = build(&planned, "macos-pkg", root.path(), None).unwrap();
    assert_eq!(fs::read(&staged).unwrap(), b"[/opt/tool]");
    assert_eq!(
        fs::read_to_string(build_dir.join("prepare.txt")).unwrap(),
        "[/opt/tool]"
    );
    let other = build(&planned, "linux-pkg", root.path(), None).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"[]");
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

    let missing = build(&planned, "macos-pkg", root.path(), None).unwrap_err();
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
    let src_link = build(&planned, "macos-pkg", root.path(), None).unwrap_err();
    insta::assert_snapshot!(format!("{src_link:#}"), @"assets.macos-pkg.file: <root>/build/App.pkg is a symlink; raw targets accept only a regular file");

    root.remove("build/App.pkg");
    root.file("build/App.pkg", b"legit");
    symlink(&secret, root.path().join("App.pkg")).unwrap();

    let dest_link = build(&planned, "macos-pkg", root.path(), None).unwrap_err();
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
    let archive = build(&planned, "darwin-arm64", root.path(), None).unwrap();
    assert_eq!(archive, root.path().join("verctl_1.2.3_macos_arm64.zip"));
    let bytes = fs::read(&archive).unwrap();
    assert_eq!(&bytes[..4], b"PK\x03\x04");
}

#[test]
fn built_in_windows_x64_packs_exe_into_default_zip() {
    let config = with(indoc::indoc! {r#"
        assets:
          build: ["true"]
          windows-x64: {}
    "#})
    .unwrap();
    let suite = Suite::new("assets-windows-x64-zip");
    let root = suite.scenario("win");
    write_cargo(&root, "1.2.3");
    root.file("target/x86_64-pc-windows-msvc/release/verctl.exe", b"MZ");

    let planned = plan(&config, root.path()).unwrap();
    let archive = build(&planned, "windows-x64", root.path(), None).unwrap();
    assert_eq!(archive, root.path().join("verctl_1.2.3_windows_x64.zip"));
    let bytes = fs::read(&archive).unwrap();
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    assert!(bytes.windows(10).any(|chunk| chunk == b"verctl.exe"));
}

#[test]
fn built_in_windows_x64_prebuilt_self_preserves_exe_in_zip() {
    let config = with(indoc::indoc! {"
        assets:
          windows-x64: {}
          windows-x64-gnu:
            format: tar.gz
    "})
    .unwrap();
    let suite = Suite::new("assets-windows-x64-prebuilt");
    let root = suite.scenario("win");
    write_cargo(&root, "1.2.3");
    let prebuilt = root.file("prebuilt/verctl.exe", b"MZ");

    let planned = plan(&config, root.path()).unwrap();
    let gnu = planned
        .matrix
        .include
        .iter()
        .find(|row| row.id == "windows-x64-gnu")
        .unwrap();
    assert_eq!(gnu.asset, "verctl_1.2.3_windows_x64_gnu.tar.gz");

    let archive = build(&planned, "windows-x64", root.path(), Some(&prebuilt)).unwrap();
    assert_eq!(archive, root.path().join("verctl_1.2.3_windows_x64.zip"));
    let bytes = fs::read(&archive).unwrap();
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    assert!(bytes.windows(10).any(|chunk| chunk == b"verctl.exe"));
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
    write_github_output(&planned, &out).unwrap();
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
    write_github_output(&ext_plan, &ext_out).unwrap();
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

    let err = build(&planned, "macos-pkg", root.path(), None).unwrap_err();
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
    let err = build(&planned, "darwin-arm64", root.path(), None).unwrap_err();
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
    write_github_output(&planned, &out).unwrap();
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

    let staged = build_all(&planned, "macos-bundle", root.path(), None).unwrap();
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
