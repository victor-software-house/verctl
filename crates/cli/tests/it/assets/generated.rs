use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use indoc::{formatdoc, indoc};
use verctl::assets;

use super::{entries, entry_bytes, json, run};
use crate::common;
use crate::common::{Root, SnapshotScope, Suite};

/// `text` with every line indented by `spaces`, so a block written at the
/// left margin can sit under a key.
fn indented(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    text.lines()
        .map(|line| [pad.as_str(), line, "\n"].concat())
        .collect()
}

/// A package whose config has `generated`, the `assets.generated` list
/// written at the left margin, with the built binary a script that prints a
/// line, already in place.
fn generated_root<'suite>(suite: &'suite Suite, name: &str, generated: &str) -> Root<'suite> {
    let root = suite.scenario(name);
    let generated = indented(generated, 2);
    let _ = common::write_config(
        &root,
        &formatdoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
            assets:
              build: ["true"]
              binary: out/{{bin}}
            {generated}  linux-x64: {{}}
        "#},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.2.3"
        "#},
    );
    let binary = root.file(
        "out/demo",
        indoc! {"
            #!/bin/sh
            echo spec of demo
        "},
    );
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).expect("chmod");
    root
}

/// A generated file is written from the built binary's output and packed
/// beside the binary.
#[test]
fn a_generated_file_is_packed_beside_the_binary() {
    let suite = Suite::new("assets-generated-pack");
    let root = generated_root(
        &suite,
        "generated",
        indoc! {r#"
            generated:
              - path: share/usage/{bin}.kdl
                run: ["{binary}"]
        "#},
    );
    json(&run(
        root.path(),
        &["release", "asset", "linux-x64", "--format", "json"],
    ));
    let tarball = root.path().join("demo_1.2.3_linux_x64.tar.gz");
    assert_eq!(entries(&tarball), ["demo", "share/usage/demo.kdl"]);
    assert_eq!(
        entry_bytes(&tarball, "share/usage/demo.kdl"),
        b"spec of demo\n"
    );
}

/// A prebuilt run packs the files the staged verctl prints, so a compiled and
/// a prebuilt tarball contain the same files.
#[test]
fn a_prebuilt_run_packs_the_spec_of_the_staged_binary() {
    let suite = Suite::new("assets-prebuilt-spec");
    let root = suite.scenario("prebuilt");
    let _ = common::write_config(
        &root,
        &formatdoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
            runners:
              box:
                labels: [ubuntu-26.04]
            assets:
              generated:
                - path: share/usage/{{bin}}.kdl
                  run: ["{{binary}}", --usage-spec]
              own:
                runner: box
                os: linux
                arch: x64
                triple: {triple}
                tarball: "{{bin}}_{{version}}_own.tar.gz"
        "#, triple = assets::BUILD_TARGET},
    );
    let version = env!("CARGO_PKG_VERSION");
    root.file(
        "Cargo.toml",
        formatdoc! {r#"
            [package]
            name = "demo"
            version = "{version}"
        "#},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .args([
            "release",
            "asset",
            "own",
            "--prebuilt-self",
            "--format",
            "json",
        ])
        .output()
        .expect("spawn");
    json(&output);
    let tarball = root.path().join(format!("demo_{version}_own.tar.gz"));
    assert_eq!(entries(&tarball), ["demo", "share/usage/demo.kdl"]);
    let spec = common::verctl()
        .arg("--usage-spec")
        .output()
        .expect("spawn verctl");
    assert_eq!(entry_bytes(&tarball, "share/usage/demo.kdl"), spec.stdout);
}

/// A command that fails fails the build by the entry's path, and no tarball
/// is written.
#[test]
fn a_failing_generated_command_names_its_path_and_writes_no_tarball() {
    let suite = Suite::new("assets-generated-fail");
    let root = generated_root(
        &suite,
        "generated",
        indoc! {r#"
            generated:
              - path: share/x.kdl
                run: ["false"]
        "#},
    );
    let output = run(root.path(), &["release", "asset", "linux-x64"]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("share/x.kdl"), "{stderr}");
    assert!(!root.exists("demo_1.2.3_linux_x64.tar.gz"));
}

/// A second `release asset` in the same tree finds the file the first one
/// wrote, replaces it, and packs the fresh output.
#[test]
fn a_second_run_in_the_same_tree_packs_the_fresh_output() {
    let suite = Suite::new("assets-second-run");
    let root = generated_root(
        &suite,
        "generated",
        indoc! {r#"
            generated:
              - path: share/usage/{bin}.kdl
                run: ["{binary}"]
        "#},
    );
    let tarball = root.path().join("demo_1.2.3_linux_x64.tar.gz");
    json(&run(
        root.path(),
        &["release", "asset", "linux-x64", "--format", "json"],
    ));
    assert_eq!(
        entry_bytes(&tarball, "share/usage/demo.kdl"),
        b"spec of demo\n"
    );
    root.file(
        "out/demo",
        indoc! {"
            #!/bin/sh
            echo newer spec of demo
        "},
    );
    json(&run(
        root.path(),
        &["release", "asset", "linux-x64", "--format", "json"],
    ));
    assert_eq!(
        entry_bytes(&tarball, "share/usage/demo.kdl"),
        b"newer spec of demo\n"
    );
}

/// Only a regular file is replaced. A directory at the path fails the build
/// by that path.
#[test]
fn a_directory_at_a_generated_path_is_refused() {
    let suite = Suite::new("assets-generated-dir");
    let root = generated_root(
        &suite,
        "generated",
        indoc! {r#"
            generated:
              - path: share/usage/demo.kdl
                run: ["echo", spec]
        "#},
    );
    root.dir("out/share/usage/demo.kdl");
    let output = run(root.path(), &["release", "asset", "linux-x64"]);
    assert!(!output.status.success(), "{output:?}");
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: assets.generated share/usage/demo.kdl: ./out/share/usage/demo.kdl is a
    link, a directory, or a device, not a regular file an earlier run left
    ");
    assert!(!root.exists("demo_1.2.3_linux_x64.tar.gz"));
}

/// A directory the build left as a link could send the file outside the
/// tarball's directory, so the build refuses it by name.
#[test]
fn a_link_in_the_generated_directory_is_refused() {
    let suite = Suite::new("assets-generated-link");
    let root = generated_root(
        &suite,
        "generated",
        indoc! {r#"
            generated:
              - path: share/usage/demo.kdl
                run: ["echo", spec]
        "#},
    );
    root.dir("elsewhere");
    symlink("../elsewhere", root.path().join("out/share")).expect("link");
    let output = run(root.path(), &["release", "asset", "linux-x64"]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("share"), "{stderr}");
    assert!(!root.exists("demo_1.2.3_linux_x64.tar.gz"));
    assert!(!root.exists("elsewhere/usage"));
}

/// A package whose `assets` mapping is `assets`, written at the left
/// margin, over an `out/` directory that has a `LICENSE`.
fn dir_root<'suite>(suite: &'suite Suite, name: &str, assets: &str) -> Root<'suite> {
    let root = suite.scenario(name);
    let assets = indented(assets, 2);
    let _ = common::write_config(
        &root,
        &formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
            assets:
            {assets}  linux-x64: {{}}
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.2.3"
        "#},
    );
    root.file("out/LICENSE", "license");
    root
}

/// A command that uses `{binary}` needs the target to have built it. A target
/// that packs files under `dir` does not promise that, so the build fails by
/// the path and `assets.generated` before it runs anything.
#[test]
fn a_generated_command_names_the_missing_binary_of_a_files_target() {
    let suite = Suite::new("assets-missing-binary");
    let root = dir_root(
        &suite,
        "dir",
        indoc! {r#"
            build: ["true"]
            dir: out
            files: [LICENSE]
            generated:
              - path: share/x.kdl
                run: ["{binary}"]
        "#},
    );
    let output = run(root.path(), &["release", "asset", "linux-x64"]);
    assert!(!output.status.success(), "{output:?}");
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: assets.generated share/x.kdl: ./out/demo is not a file, and its `run` uses
    it as {binary}
    ");
    assert!(!root.exists("demo_1.2.3_linux_x64.tar.gz"));
}

/// The tarball stores the path the way the file system keeps it, with no
/// `.` component and no repeated separator, and its case as written.
#[test]
fn a_generated_file_is_packed_under_its_plain_path() {
    let suite = Suite::new("assets-plain-path");
    let root = generated_root(
        &suite,
        "generated",
        indoc! {r#"
            generated:
              - path: ./Share//usage/{bin}.kdl
                run: ["{binary}"]
        "#},
    );
    json(&run(
        root.path(),
        &["release", "asset", "linux-x64", "--format", "json"],
    ));
    let tarball = root.path().join("demo_1.2.3_linux_x64.tar.gz");
    assert_eq!(entries(&tarball), ["demo", "Share/usage/demo.kdl"]);
}

/// A packed name that starts with `-` reaches tar as a file name.
#[test]
fn a_packed_name_that_starts_with_a_dash_is_not_an_option() {
    let suite = Suite::new("assets-dash-name");
    let root = dir_root(
        &suite,
        "dir",
        indoc! {r#"
            build: ["true"]
            dir: out
            files: ["-notes.txt"]
        "#},
    );
    root.file("out/-notes.txt", "notes");
    json(&run(
        root.path(),
        &["release", "asset", "linux-x64", "--format", "json"],
    ));
    let tarball = root.path().join("demo_1.2.3_linux_x64.tar.gz");
    assert_eq!(entries(&tarball), ["-notes.txt"]);
}

#[test]
fn release_asset_stages_raw_file_rejects_symlinks_builds_zip_and_refuses_external() {
    let suite = Suite::new("assets-raw-zip-external");
    let root = suite.scenario("formats");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
            runners:
              mac:
                labels: [xcode-27]
            assets:
              build: ["true"]
              binary: out/{bin}
              darwin-arm64:
                format: zip
              macos-pkg:
                runner: mac
                format: raw
                build: ["true"]
                file: build/App.pkg
              external-pkg:
                format: raw
                external: true
                name: Signed.pkg
        "#},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.2.3"
        "#},
    );
    let binary = root.file(
        "out/demo",
        indoc! {"
            #!/bin/sh
            echo ok
        "},
    );
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).expect("chmod");
    root.file("build/App.pkg", b"raw-installer");

    let raw_out = run(root.path(), &["release", "asset", "macos-pkg"]);
    assert!(raw_out.status.success(), "{raw_out:?}");
    assert_eq!(root.read_bytes("App.pkg"), b"raw-installer");

    let zip_out = run(root.path(), &["release", "asset", "darwin-arm64"]);
    assert!(zip_out.status.success(), "{zip_out:?}");
    let zip_bytes = root.read_bytes("demo_1.2.3_macos_arm64.zip");
    assert_eq!(&zip_bytes[..4], b"PK\x03\x04");

    let ext_out = run(root.path(), &["release", "asset", "external-pkg"]);
    assert!(!ext_out.status.success(), "{ext_out:?}");
    insta::assert_snapshot!(String::from_utf8_lossy(&ext_out.stderr), @r#"
    ver: target "external-pkg" is external; build it in its own job and pass it to
    `verctl release --assets-dir`
    "#);

    let outside = suite.scenario("outside");
    let escape = outside.file("escape.pkg", b"escape");
    root.remove("build/App.pkg");
    symlink(&escape, root.path().join("build/App.pkg")).expect("symlink");
    let sym_out = run(root.path(), &["release", "asset", "macos-pkg"]);
    assert!(!sym_out.status.success(), "{sym_out:?}");
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .path(outside.path(), "<outside>")
        .bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&sym_out.stderr), @"
    ver: assets.macos-pkg.file: ./build/App.pkg is a symlink; raw targets accept
    only a regular file
    ");
}
