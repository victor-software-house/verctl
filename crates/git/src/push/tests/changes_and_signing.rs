use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::process::Command;
use std::{fs, slice};

use indoc::indoc;
use verctl_test_support::{GitScenario, Suite, git};

use super::{commit_cargo_change, gpgsig_header_lines};
use crate::commit::{
    BranchChange, EntryMode, absolute_workdir, prepare_branch_changes, write_commit_on_branch,
};
use crate::discover;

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
    let signed_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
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
        "verctl/release/main",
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
        "verctl/release/main",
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
fn prepare_branch_changes_classifies_regular_and_executable_modes() {
    let suite = Suite::new("git-prepare-changes");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file(
                ".changeset/a.md",
                indoc! {"
                    ---
                    demo: patch
                    ---

                    Fix.
                "},
            );
            repo.file(
                "scripts/existing.sh",
                indoc! {"
                    #!/bin/sh
                    echo old
                "},
            );
        })
        .build();

    let existing_exec = built.path().join("scripts/existing.sh");
    fs::set_permissions(&existing_exec, Permissions::from_mode(0o755)).unwrap();
    git(built.path(), &["add", "scripts/existing.sh"]);
    git(built.path(), &["commit", "-q", "-m", "chmod existing"]);

    assert!(
        prepare_branch_changes(built.path(), &[Path::new("Cargo.toml").to_path_buf()])
            .unwrap()
            .is_none()
    );

    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    built.root().file(
        "scripts/existing.sh",
        indoc! {"
            #!/bin/sh
            echo new
        "},
    );
    built.root().remove(".changeset/a.md");

    let eligible = prepare_branch_changes(
        built.path(),
        &[
            built.path().join("Cargo.toml"),
            existing_exec.clone(),
            built.path().join(".changeset/a.md"),
        ],
    )
    .unwrap()
    .expect("changes");
    assert!(eligible.is_github_graphql_eligible());
    assert!(eligible.changes.iter().any(|change| matches!(
        change,
        BranchChange::AddOrUpdate {
            path,
            mode: EntryMode::Executable,
            previous_mode: Some(EntryMode::Executable),
            contents: _,
        } if path == "scripts/existing.sh"
    )));
    assert!(eligible.changes.iter().any(|change| matches!(
        change,
        BranchChange::Delete { path } if path == ".changeset/a.md"
    )));

    fs::set_permissions(&existing_exec, Permissions::from_mode(0o644)).unwrap();
    let downgraded = prepare_branch_changes(built.path(), slice::from_ref(&existing_exec))
        .unwrap()
        .expect("mode downgrade");
    assert!(
        !downgraded.is_github_graphql_eligible(),
        "downgrading 100755 to 100644 must route through Smart HTTP"
    );

    let new_exec = built.root().file(
        "scripts/new.sh",
        indoc! {"
            #!/bin/sh
            echo hi
        "},
    );
    fs::set_permissions(&new_exec, Permissions::from_mode(0o755)).unwrap();
    let with_new_exec = prepare_branch_changes(built.path(), &[new_exec])
        .unwrap()
        .expect("new exec");
    assert!(!with_new_exec.is_github_graphql_eligible());
}

#[test]
fn prepare_branch_changes_routes_dangling_and_replaced_symlinks_to_smart_http() {
    let suite = Suite::new("git-prepare-symlinks");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();

    let dangling = built.path().join("dangling.link");
    symlink("missing-target", &dangling).unwrap();
    let with_dangling = prepare_branch_changes(built.path(), slice::from_ref(&dangling))
        .unwrap()
        .expect("dangling link");
    assert!(!with_dangling.is_github_graphql_eligible());
    assert!(matches!(
        with_dangling.changes.as_slice(),
        [BranchChange::AddOrUpdate {
            path,
            mode: EntryMode::Symlink,
            previous_mode: None,
            contents,
        }] if path == "dangling.link" && contents == b"missing-target"
    ));

    git(built.path(), &["add", "dangling.link"]);
    git(built.path(), &["commit", "-q", "-m", "add symlink"]);
    built.root().remove("dangling.link");
    built.root().file("dangling.link", "now a regular file\n");
    let replaced_symlink = prepare_branch_changes(built.path(), &[dangling])
        .unwrap()
        .expect("symlink replaced by file");
    assert!(
        !replaced_symlink.is_github_graphql_eligible(),
        "replacing 120000 symlink with 100644 regular file must route through Smart HTTP"
    );
    assert!(matches!(
        replaced_symlink.changes.as_slice(),
        [BranchChange::AddOrUpdate {
            path,
            mode: EntryMode::Regular,
            previous_mode: Some(EntryMode::Symlink),
            contents: _,
        }] if path == "dangling.link"
    ));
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
    let oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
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
fn prepare_branch_changes_deduplicates_paths_and_skips_noops() {
    let suite = Suite::new("git-prepare-dedup");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file("README.md", "unchanged\n");
            repo.file(
                ".changeset/a.md",
                indoc! {"
                    ---
                    demo: patch
                    ---

                    Fix.
                "},
            );
        })
        .build();

    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    built.root().remove(".changeset/a.md");

    let prepared = prepare_branch_changes(
        built.path(),
        &[
            built.path().join("Cargo.toml"),
            built.path().join("./Cargo.toml"),
            built.path().join("README.md"),
            built.path().join(".changeset/a.md"),
            built.path().join(".changeset/a.md"),
            built.path().join("never-existed.md"),
        ],
    )
    .unwrap()
    .expect("deduplicated changes");

    assert!(prepared.is_github_graphql_eligible());
    assert_eq!(
        prepared.changes,
        vec![
            BranchChange::Delete {
                path: ".changeset/a.md".into(),
            },
            BranchChange::AddOrUpdate {
                path: "Cargo.toml".into(),
                mode: EntryMode::Regular,
                contents: b"version = \"0.1.1\"\n".to_vec(),
                previous_mode: Some(EntryMode::Regular),
            },
        ]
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
