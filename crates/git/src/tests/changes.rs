use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::{fs, slice};

use indoc::indoc;
use verctl_test_support::{GitScenario, Suite, git};

use crate::commit::{BranchChange, EntryMode, prepare_branch_changes};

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
