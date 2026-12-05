//! The `release asset` command, run through the binary. It covers package
//! tarballs, which it builds and never uploads, and vendored sets beside
//! them, whose archives it uploads unless `--dry-run`. It also covers what
//! `release packslip` refuses before it reaches GitHub.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output};

use indoc::{formatdoc, indoc};
use verctl::assets;

use crate::common::{self, Root, SnapshotScope, Suite, TestRepo};

fn run(root: &Path, args: &[&str]) -> Output {
    common::verctl()
        .current_dir(root)
        .args(args)
        .output()
        .expect("spawn")
}

fn json(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json")
}

/// The entries of the gzipped tarball at `path`, as `tar` lists them.
fn entries(path: &Path) -> Vec<String> {
    let output = Command::new("tar")
        .arg("tzf")
        .arg(path)
        .output()
        .expect("spawn tar");
    assert!(output.status.success(), "tar tzf {}", path.display());
    String::from_utf8(output.stdout)
        .expect("utf-8")
        .lines()
        .map(str::to_owned)
        .collect()
}

/// A package config from before vendored sets existed. Its build does nothing
/// over a binary already in place, so only the packing is under test.
#[test]
fn a_package_target_plans_and_packs_as_before() {
    let suite = Suite::new("assets-package-target");
    let root = suite.scenario("package");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
            assets:
              build: ["true"]
              binary: out/{bin}
              linux-x64: {}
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
    root.file("out/demo", "binary");
    let report = json(&run(
        root.path(),
        &[
            "release",
            "asset",
            "linux-x64",
            "--dry-run",
            "--format",
            "json",
        ],
    ));
    assert_eq!(
        report,
        serde_json::json!({
            "bin": "demo",
            "version": "1.2.3",
            "tag": "v1.2.3",
            "has_assets": true,
            "matrix": {
                "include": [{
                    "id": "linux-x64",
                    "machine": "ubuntu-26.04",
                    "labels": ["ubuntu-26.04"],
                    "os": "linux",
                    "arch": "x64",
                    "triple": "x86_64-unknown-linux-gnu",
                    "asset": "demo_1.2.3_linux_x64.tar.gz"
                }]
            },
            "tarball": "./demo_1.2.3_linux_x64.tar.gz"
        })
    );
    assert_eq!(
        entries(&root.path().join("demo_1.2.3_linux_x64.tar.gz")),
        ["demo"]
    );
}

/// The bytes of the entry `name` in the gzipped tarball at `path`.
fn entry_bytes(path: &Path, name: &str) -> Vec<u8> {
    let output = Command::new("tar")
        .arg("xzOf")
        .arg(path)
        .arg(name)
        .output()
        .expect("spawn tar");
    assert!(output.status.success(), "tar xzOf {}", path.display());
    output.stdout
}

/// `release asset --prebuilt-self` packs the running verctl, unchanged, for a
/// target of the triple it was compiled for, and compiles a target of another
/// triple. `VERCTL_PREBUILT_SELF=false` leaves it off, so even the first
/// target compiles, and `true` turns it on.
#[test]
fn prebuilt_self_packs_this_verctl_only_for_its_own_triple() {
    let suite = Suite::new("assets-prebuilt-self");
    let root = suite.scenario("prebuilt");
    let _ = common::write_config(
        &root,
        &include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/assets/prebuilt-self.yaml"
        ))
        .replace("__TRIPLE__", assets::BUILD_TARGET),
    );
    root.file(
        "Cargo.toml",
        formatdoc! {r#"
            [package]
            name = "demo"
            version = "{version}"
        "#, version = env!("CARGO_PKG_VERSION")},
    );
    let version = env!("CARGO_PKG_VERSION");
    let own = fs::read(env!("CARGO_BIN_EXE_ver")).expect("ver");
    let build = |target: &str, prebuilt_self: &str| {
        let output = common::verctl()
            .current_dir(root.path())
            .env("VERCTL_PREBUILT_SELF", prebuilt_self)
            .args(["release", "asset", target, "--format", "json"])
            .output()
            .expect("spawn");
        json(&output);
        entry_bytes(
            &root.path().join(format!("demo_{version}_{target}.tar.gz")),
            "demo",
        )
    };
    assert_eq!(build("own", "true"), own, "own packs this verctl");
    assert_eq!(build("other", "true"), b"compiled");
    assert_eq!(build("own", "false"), b"compiled");
}

/// `--prebuilt-self` refuses a release of another version than this
/// verctl's, before it builds anything.
#[test]
fn prebuilt_self_refuses_another_version() {
    let suite = Suite::new("assets-prebuilt-wrong-version");
    let root = suite.scenario("wrong-version");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
            assets:
              build: ["false"]
              binary: out/{bin}
              linux-x64: {}
        "#},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "9.9.9"
        "#},
    );
    let output = run(
        root.path(),
        &["release", "asset", "linux-x64", "--prebuilt-self"],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!(
            "--prebuilt-self packs verctl {}, and the release is 9.9.9",
            env!("CARGO_PKG_VERSION")
        )),
        "{stderr}"
    );
    assert!(!root.exists("demo_9.9.9_linux_x64.tar.gz"));
}

/// No command verctl starts inherits a registry token's variable: only the
/// publisher gets the token, under its own name. The build writes the
/// environment it sees.
#[test]
fn a_build_inherits_no_registry_token() {
    let suite = Suite::new("assets-no-registry-token");
    let root = suite.scenario("env");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
            assets:
              build: ["sh", "-c", "env > seen"]
              binary: out/{bin}
              linux-x64: {}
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
    root.file("out/demo", "binary");
    let output = common::verctl()
        .current_dir(root.path())
        .env("VERCTL_REGISTRY_TOKEN", "registry-token-value")
        .env("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trusted-token-value")
        .env("BUILD_SEES", "this")
        .args([
            "release",
            "asset",
            "linux-x64",
            "--dry-run",
            "--format",
            "json",
        ])
        .output()
        .expect("spawn");
    json(&output);
    let seen = root.read("seen");
    let lines: Vec<&str> = seen.lines().collect();
    let build_sees: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| line.starts_with("BUILD_SEES="))
        .collect();
    assert_eq!(build_sees, ["BUILD_SEES=this"], "{seen}");
    assert!(
        !lines.iter().any(|line| {
            line.starts_with("VERCTL_REGISTRY_TOKEN=")
                || line.starts_with("VERCTL_TRUSTED_PUBLISHING_TOKEN=")
                || line.ends_with("-token-value")
        }),
        "{seen}"
    );
}

/// A package whose release is two executables, a service unit, and a licence,
/// all already in place under the triple's directory.
fn files_root<'suite>(suite: &'suite Suite, name: &str) -> Root<'suite> {
    let root = suite.scenario(name);
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
            assets:
              build: ["true"]
              dir: out/{triple}
              files: [demo, demod, "demod@.service", LICENSE]
              linux-x64: {}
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
    for file in ["demo", "demod", "demod@.service", "LICENSE"] {
        root.file(format!("out/x86_64-unknown-linux-gnu/{file}"), file);
    }
    root
}

#[test]
fn a_package_target_packs_the_listed_files() {
    let suite = Suite::new("assets-listed-files");
    let root = files_root(&suite, "files");
    let report = json(&run(
        root.path(),
        &[
            "release",
            "asset",
            "linux-x64",
            "--dry-run",
            "--format",
            "json",
        ],
    ));
    assert_eq!(report["tarball"], "./demo_1.2.3_linux_x64.tar.gz");
    assert_eq!(
        entries(&root.path().join("demo_1.2.3_linux_x64.tar.gz")),
        ["demo", "demod", "demod@.service", "LICENSE"]
    );
}

/// A package tarball is built and never uploaded, so the step needs no token.
/// `release --assets-dir` uploads it. The root is no repository, no token is
/// set, and the GitHub API address is closed, so any request would fail the
/// run.
#[test]
fn a_package_tarball_is_built_and_never_uploaded() {
    let suite = Suite::new("assets-never-uploaded");
    let root = files_root(&suite, "files");
    let output = common::verctl()
        .current_dir(root.path())
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .args(["release", "asset", "linux-x64", "--format", "json"])
        .output()
        .expect("spawn");
    let report = json(&output);
    assert_eq!(report["tarball"], "./demo_1.2.3_linux_x64.tar.gz");
    assert!(report.get("uploaded").is_none(), "{report}");
    assert_eq!(
        entries(&root.path().join("demo_1.2.3_linux_x64.tar.gz")),
        ["demo", "demod", "demod@.service", "LICENSE"]
    );
}

/// A `--dry-run` written before `asset` takes effect for the step. The root is
/// no repository and contains no token, so uploading the vendored archive would
/// fail the run.
#[test]
fn a_dry_run_before_asset_uploads_no_vendored_archive() {
    let suite = Suite::new("assets-dry-run-vendored");
    let root = vendored_root(&suite, "vendored");
    let report = json(&run(
        root.path(),
        &[
            "release",
            "-n",
            "asset",
            "linux-x64",
            "--vendored",
            "libexample",
            "--format",
            "json",
        ],
    ));
    assert_eq!(report["archive"], "./libexample-1.4.0-linux-x64.tar.gz");
    assert!(report["uploaded"].is_null(), "{report}");
}

/// A `--config` written after `asset` wins over one written before it, even
/// when it names the default path.
#[test]
fn a_config_after_asset_wins_over_one_before_it() {
    let suite = Suite::new("assets-config-precedence");
    let root = files_root(&suite, "files");
    let report = json(&run(
        root.path(),
        &[
            "release",
            "-c",
            "missing.yaml",
            "asset",
            "linux-x64",
            "-c",
            ".config/ver.yaml",
            "--dry-run",
            "--format",
            "json",
        ],
    ));
    assert_eq!(report["tarball"], "./demo_1.2.3_linux_x64.tar.gz");
}

/// The build runs as a child of a job that has a `GITHUB_TOKEN` able to
/// write contents, and sees neither GitHub credential.
#[test]
fn an_asset_build_sees_no_github_credential() {
    let suite = Suite::new("assets-no-github-cred");
    let root = files_root(&suite, "files");
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
            assets:
              build: ["sh", "-c", 'printf "[%s][%s]" "$GITHUB_TOKEN" "$GH_TOKEN" > seen']
              dir: out/{triple}
              files: [demo, demod, "demod@.service", LICENSE]
              linux-x64: {}
        "#},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .env("GITHUB_TOKEN", "github")
        .env("GH_TOKEN", "gh")
        .args(["release", "asset", "linux-x64", "--dry-run"])
        .output()
        .expect("spawn");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(root.read("seen"), "[][]");
}

#[test]
fn a_package_file_missing_after_the_build_is_named() {
    let suite = Suite::new("assets-missing-file");
    let root = files_root(&suite, "files");
    root.remove("out/x86_64-unknown-linux-gnu/demod@.service");
    let output = run(root.path(), &["release", "asset", "linux-x64", "--dry-run"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("demod@.service is missing"), "{stderr}");
}

/// [`files_root`], with `linux-x64` listing its own files in place of the
/// shared list.
fn target_files_root<'suite>(suite: &'suite Suite, name: &str) -> Root<'suite> {
    let root = files_root(suite, name);
    let _ = common::write_config(
        &root,
        indoc! {r#"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
            assets:
              build: ["true"]
              dir: out/{triple}
              files: [demo, demod, "demod@.service", LICENSE]
              linux-x64:
                files: [demo, LICENSE]
        "#},
    );
    root
}

#[test]
fn a_target_packs_its_own_files() {
    let suite = Suite::new("assets-target-files");
    let root = target_files_root(&suite, "target");
    json(&run(
        root.path(),
        &[
            "release",
            "asset",
            "linux-x64",
            "--dry-run",
            "--format",
            "json",
        ],
    ));
    assert_eq!(
        entries(&root.path().join("demo_1.2.3_linux_x64.tar.gz")),
        ["demo", "LICENSE"]
    );
}

#[test]
fn a_target_file_missing_after_the_build_names_its_list() {
    let suite = Suite::new("assets-target-missing");
    let root = target_files_root(&suite, "target");
    root.remove("out/x86_64-unknown-linux-gnu/LICENSE");
    let output = run(root.path(), &["release", "asset", "linux-x64", "--dry-run"]);
    assert!(!output.status.success());
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: assets.linux-x64.files: ./out/x86_64-unknown-linux-gnu/LICENSE is missing
    after the build
    ");
}

const VENDORED: &str = indoc! {r"
    runners:
      linux:
        labels: [ubuntu-26.04]
      macos:
        labels: [macos-15]
    vendored:
      libexample:
        version: 1.4.0
        dir: out/{id}
        files: [lib/libexample.a, include, LICENSE]
        targets:
          linux-x64:
            runner: linux
          macos-arm64:
            runner: macos
"};

fn vendored_root<'suite>(suite: &'suite Suite, name: &str) -> Root<'suite> {
    let root = suite.scenario(name);
    let _ = common::write_config(&root, VENDORED);
    root.file("out/linux-x64/lib/libexample.a", "archive");
    root.file("out/linux-x64/include/example/vt.h", "header");
    root.file("out/linux-x64/LICENSE", "MIT");
    root
}

/// A repository that releases no package of its own still vendors, and the
/// variable selects the set as the flag would.
#[test]
fn a_vendored_target_packs_the_listed_files() {
    let suite = Suite::new("assets-vendored-pack");
    let root = vendored_root(&suite, "vendored");
    let output = common::verctl()
        .current_dir(root.path())
        .args([
            "release",
            "asset",
            "linux-x64",
            "--dry-run",
            "--format",
            "json",
        ])
        .env("VERCTL_VENDORED", "libexample")
        .output()
        .expect("spawn");
    let report = json(&output);
    assert_eq!(report["tag"], "libexample-1.4.0");
    assert_eq!(report["version"], "1.4.0");
    assert_eq!(
        report["targets"][1]["asset"],
        "libexample-1.4.0-macos-arm64.tar.gz"
    );
    assert_eq!(report["targets"][1]["labels"][0], "macos-15");
    assert_eq!(report["archive"], "./libexample-1.4.0-linux-x64.tar.gz");
    let mut listed = entries(&root.path().join("libexample-1.4.0-linux-x64.tar.gz"));
    listed.sort();
    assert_eq!(
        listed,
        [
            "LICENSE",
            "include/",
            "include/example/",
            "include/example/vt.h",
            "lib/libexample.a"
        ]
    );
}

#[test]
fn a_vendored_file_missing_after_the_build_is_named() {
    let suite = Suite::new("assets-vendored-missing");
    let root = vendored_root(&suite, "vendored");
    root.remove("out/linux-x64/LICENSE");
    let output = run(
        root.path(),
        &[
            "release",
            "asset",
            "linux-x64",
            "--dry-run",
            "--vendored",
            "libexample",
        ],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LICENSE is missing after the build"),
        "{stderr}"
    );
}

/// `status --vendored` writes the set's asset outputs in the packages' shape
/// and nothing else. It needs no token, fetches no history, and looks up no
/// release. No token is set and the GitHub API address is closed, so any of
/// those would fail the run.
#[test]
fn a_vendored_set_writes_the_same_step_outputs() {
    let suite = Suite::new("assets-vendored-outputs");
    let repo = TestRepo::init(vendored_root(&suite, "vendored"));
    repo.commit("chore: vendor");
    let out = repo.path().join("github-output");
    let output = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .args([
            "status",
            "--vendored",
            "libexample",
            "--github-output",
            out.to_str().expect("utf-8"),
        ])
        .output()
        .expect("spawn");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        repo.root().read("github-output"),
        indoc! {r#"
            has_assets=true
            tag=libexample-1.4.0
            matrix={"include":[{"id":"linux-x64","labels":["ubuntu-26.04"]},{"id":"macos-arm64","labels":["macos-15"]}]}
        "#}
    );
}

/// `release asset` uploads no package tarball, so it takes no tag, and a
/// vendored set declares its own.
#[test]
fn release_asset_takes_no_tag() {
    let suite = Suite::new("assets-no-tag");
    let root = files_root(&suite, "files");
    let output = run(
        root.path(),
        &["release", "asset", "linux-x64", "--tag", "v1.0.0"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--tag"), "{stderr}");
}

#[test]
fn an_undeclared_vendored_set_lists_the_declared_ones() {
    let suite = Suite::new("assets-undeclared-vendored");
    let root = vendored_root(&suite, "vendored");
    let output = run(
        root.path(),
        &["release", "asset", "linux-x64", "--vendored", "nope"],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("declared: libexample"), "{stderr}");
}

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

/// A repository that signs a packslip: one target, and a manifest git tracks.
fn packslip_root<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: app
                path: Cargo.toml
            packslip: { manifest: .config/packslip.toml }
            assets:
              linux-x64: {}
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "1.2.0"
        "#},
    )
    .file(".config/packslip.toml", "bin = [\"app\"]\n");
    repo.commit("chore: packslip");
    repo
}

/// `release packslip` in `root`, with the plan values in the variables the
/// release workflow sets.
fn packslip(root: &Path) -> Command {
    let mut command = common::verctl();
    command
        .current_dir(root)
        .args(["release", "packslip"])
        .env("VERCTL_TAG", "v1.2.0")
        .env("VERCTL_RELEASE_VERSION", "1.2.0")
        .env("VERCTL_COMMIT", "0123456789abcdef0123456789abcdef01234567")
        .env("VERCTL_ASSETS_DIR", root.join("assets"))
        .env("GITHUB_REPOSITORY", "acme/app");
    command
}

#[test]
fn release_packslip_without_packslip_on_path_says_so() {
    let suite = Suite::new("assets-packslip-missing-bin");
    let repo = packslip_root(&suite, "packslip");
    let empty = repo.root().dir("empty");
    let output = packslip(repo.path())
        .env("VERCTL_PACKSLIP_KEY", "key text")
        .env("PATH", &empty)
        .output()
        .expect("spawn");
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: packslip is not on PATH: run `release packslip` through `mise run ver`,
    whose task installs it, or install packslip
    ");
}

/// A key-signed bundle is verified against `packslip.pubkey`, which packslip
/// cannot derive from the secret key, so a key without it fails the run
/// before any request.
#[test]
fn release_packslip_with_a_key_and_no_public_key_refuses() {
    let suite = Suite::new("assets-packslip-no-pubkey");
    let repo = packslip_root(&suite, "packslip");
    let stub = repo.root().file("bin/packslip", "#!/bin/sh\n");
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("chmod");
    let output = packslip(repo.path())
        .env("VERCTL_PACKSLIP_KEY", "key text")
        .env("PATH", repo.path().join("bin"))
        .output()
        .expect("spawn");
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: packslip.pubkey is unset: set it to the line of the release.pub that
    `packslip keygen` wrote, so the signed bundle can be verified
    ");
}

/// A keyless signature needs the job's OIDC token, so a run without the two
/// variables the runner sets fails before any request, naming both.
#[test]
fn release_packslip_keyless_without_the_oidc_variables_refuses() {
    let suite = Suite::new("assets-packslip-no-oidc");
    let repo = packslip_root(&suite, "packslip");
    let stub = repo.root().file("bin/packslip", "#!/bin/sh\n");
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("chmod");
    let output = packslip(repo.path())
        .env("PATH", repo.path().join("bin"))
        .env_remove("ACTIONS_ID_TOKEN_REQUEST_URL")
        .env_remove("ACTIONS_ID_TOKEN_REQUEST_TOKEN")
        .output()
        .expect("spawn");
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: keyless signing needs the job's OIDC token, and
    ACTIONS_ID_TOKEN_REQUEST_URL or ACTIONS_ID_TOKEN_REQUEST_TOKEN is unset: run on
    GitHub Actions with `id-token: write`, or sign with VERCTL_PACKSLIP_KEY
    ");
}

/// A blank secret would sign keyless and write the release to the public
/// log, so the run fails instead.
#[test]
fn release_packslip_with_a_blank_key_refuses() {
    let suite = Suite::new("assets-packslip-blank-key");
    let repo = packslip_root(&suite, "packslip");
    let output = packslip(repo.path())
        .env("VERCTL_PACKSLIP_KEY", "  ")
        .output()
        .expect("spawn");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("VERCTL_PACKSLIP_KEY is blank"), "{stderr}");
}

#[test]
fn release_packslip_without_a_packslip_in_the_config_says_so() {
    let suite = Suite::new("assets-packslip-unset");
    let root = files_root(&suite, "files");
    let output = packslip(root.path()).output().expect("spawn");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("sets no `packslip`"), "{stderr}");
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
