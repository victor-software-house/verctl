use indoc::indoc;

use super::{entries, files_root, json, run};
use crate::common;
use crate::common::{Root, Suite, TestRepo};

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
