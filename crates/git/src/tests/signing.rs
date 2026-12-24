use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use indoc::indoc;
use verctl_core::env::version_branch;
use verctl_test_support::{GitScenario, Suite, git};

use crate::commit::{absolute_workdir, write_commit_on_branch};
use crate::discover;

fn commit_cargo_change(repo_dir: &Path, message: &str) -> Result<gix::ObjectId> {
    let repo = discover(repo_dir)?;
    let workdir = absolute_workdir(&repo)?;
    let parent = repo.head_commit()?;
    let branch = version_branch("main");
    write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        &branch,
        message,
        &[repo_dir.join("Cargo.toml")],
    )?
    .context("expected Cargo.toml commit")
}

fn gpgsig_header_lines(raw_commit: &str) -> Vec<&str> {
    raw_commit
        .lines()
        .take_while(|line| !line.is_empty())
        .filter(|line| line.starts_with("gpgsig ") || line.starts_with(' '))
        .collect()
}

#[test]
fn ssh_commit_signing_produces_git_verified_signature_and_validates_config() {
    let suite = Suite::new("git-ssh-signing");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();

    let key_dir = suite.scenario("keys");
    let key_path = key_dir.path().join("id_ed25519");
    let keygen = Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "test@example.com",
            "-f",
            key_path.to_str().expect("utf8"),
        ])
        .status()
        .expect("run ssh-keygen");
    assert!(keygen.success(), "ssh-keygen failed");

    git(built.path(), &["config", "commit.gpgsign", "true"]);
    git(built.path(), &["config", "gpg.format", "ssh"]);
    git(
        built.path(),
        &["config", "user.signingkey", key_path.to_str().unwrap()],
    );
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let branch = version_branch("main");
    let signed_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        &branch,
        "chore(release): signed version commit",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("signed commit");

    let raw_commit = git(built.path(), &["cat-file", "-p", &signed_oid.to_string()]);
    assert!(
        raw_commit.contains("gpgsig -----BEGIN SSH SIGNATURE-----"),
        "{raw_commit}"
    );

    let pubkey = key_dir.read("id_ed25519.pub");
    let allowed = key_dir.file("allowed_signers", format!("* {pubkey}"));
    let verify = Command::new("git")
        .current_dir(built.path())
        .args([
            "-c",
            &format!("gpg.ssh.allowedSignersFile={}", allowed.display()),
            "verify-commit",
            &signed_oid.to_string(),
        ])
        .output()
        .expect("run git verify-commit");
    assert!(
        verify.status.success(),
        "git verify-commit failed: {}",
        String::from_utf8_lossy(&verify.stderr)
    );

    git(built.path(), &["config", "--unset", "user.signingkey"]);
    let repo = discover(built.path()).unwrap();
    let parent = repo.head_commit().unwrap();
    let err = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        &branch,
        "chore",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "commit.gpgsign is true, but user.signingkey is unset"
    );

    git(built.path(), &["config", "user.signingkey", "dummy"]);
    git(built.path(), &["config", "gpg.format", "x509"]);
    let repo = discover(built.path()).unwrap();
    let parent = repo.head_commit().unwrap();
    let err = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        &branch,
        "chore",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        r#"unsupported gpg.format "x509": expected "ssh" or "openpgp""#
    );
}

#[test]
fn ssh_key_literal_writes_0600_temp_file_for_program() {
    let suite = Suite::new("git-ssh-literal");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let stub_dir = suite.scenario("stub");
    let stub = stub_dir.file(
        "fake-ssh-keygen.sh",
        indoc! {r"
            #!/bin/sh
            cat >/dev/null
            printf '%s\n' '-----BEGIN SSH SIGNATURE-----' 'U1NIU0lH' '-----END SSH SIGNATURE-----'
        "},
    );
    fs::set_permissions(&stub, Permissions::from_mode(0o755)).unwrap();

    git(built.path(), &["config", "commit.gpgsign", "true"]);
    git(built.path(), &["config", "gpg.format", "ssh"]);
    git(
        built.path(),
        &["config", "gpg.ssh.program", stub.to_str().unwrap()],
    );
    git(
        built.path(),
        &[
            "config",
            "user.signingkey",
            "key::ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKeyLiteral",
        ],
    );
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let branch = version_branch("main");
    let oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        &branch,
        "chore: key literal",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("commit");
    let raw = git(built.path(), &["cat-file", "-p", &oid.to_string()]);
    assert!(
        raw.contains("gpgsig -----BEGIN SSH SIGNATURE-----"),
        "{raw}"
    );
}

#[test]
fn openpgp_signing_and_edge_cases() {
    let suite = Suite::new("git-openpgp-signing");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let stub_dir = suite.scenario("stub");
    let pgp_stub = stub_dir.file(
        "fake-gpg.sh",
        indoc! {r"
            #!/bin/sh
            cat >/dev/null
            printf '%s\n' '-----BEGIN PGP SIGNATURE-----' 'UEdQU0lH' '-----END PGP SIGNATURE-----'
        "},
    );
    fs::set_permissions(&pgp_stub, Permissions::from_mode(0o755)).unwrap();
    let bad_stub = stub_dir.file(
        "bad-gpg.sh",
        indoc! {r"
            #!/bin/sh
            cat >/dev/null
            printf '%s\n' 'not a signature'
        "},
    );
    fs::set_permissions(&bad_stub, Permissions::from_mode(0o755)).unwrap();

    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    git(built.path(), &["config", "commit.gpgsign", "true"]);
    git(built.path(), &["config", "gpg.format", "openpgp"]);
    git(
        built.path(),
        &["config", "gpg.program", pgp_stub.to_str().unwrap()],
    );
    git(built.path(), &["config", "user.signingkey", "ABCD1234"]);

    let signed_oid = commit_cargo_change(built.path(), "chore: openpgp signed").unwrap();
    let signed_raw = git(built.path(), &["cat-file", "-p", &signed_oid.to_string()]);
    assert_eq!(
        gpgsig_header_lines(&signed_raw),
        vec![
            "gpgsig -----BEGIN PGP SIGNATURE-----",
            " UEdQU0lH",
            " -----END PGP SIGNATURE-----",
        ]
    );

    git(built.path(), &["config", "commit.gpgsign", "false"]);
    let unsigned_oid = commit_cargo_change(built.path(), "chore: unsigned").unwrap();
    let unsigned_raw = git(built.path(), &["cat-file", "-p", &unsigned_oid.to_string()]);
    assert!(
        gpgsig_header_lines(&unsigned_raw).is_empty(),
        "{unsigned_raw}"
    );

    git(built.path(), &["config", "commit.gpgsign", "true"]);
    git(built.path(), &["config", "gpg.format", "ssh"]);
    git(built.path(), &["config", "user.signingkey", "key::"]);
    let err = commit_cargo_change(built.path(), "chore: empty key literal").unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "user.signingkey `key::` literal is empty"
    );

    git(built.path(), &["config", "gpg.format", "openpgp"]);
    git(
        built.path(),
        &["config", "gpg.program", bad_stub.to_str().unwrap()],
    );
    git(built.path(), &["config", "user.signingkey", "ABCD1234"]);
    let err = commit_cargo_change(built.path(), "chore: bad signature").unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        format!(
            "{} did not emit an armored PGP signature",
            bad_stub.display()
        )
    );
}
