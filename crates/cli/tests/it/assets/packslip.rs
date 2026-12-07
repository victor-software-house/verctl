use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use indoc::indoc;

use super::files_root;
use crate::common;
use crate::common::{Suite, TestRepo};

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
