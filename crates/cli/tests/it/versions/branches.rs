use std::path::Path;

use verctl::versions::Skip;
use verctl::{git, versions};

use super::{ORIGIN, check_cmd, load, repo_with_origin_main, run, version_pr, write_crate};
use crate::common::{Suite, TestRepo};

/// A repository whose `main` released 1.0.1 after `next` branched from it at
/// 1.0.0, with both branches tracked on `origin` and HEAD on `next`.
pub(super) fn repo_with_next<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = repo_with_origin_main(suite, name, "1.0.0");
    repo.git(&["checkout", "-q", "-b", "next"]);
    repo.file("next.txt", "next\n");
    let next = repo.commit("next work");
    repo.git(&["update-ref", "refs/remotes/origin/next", &next]);
    repo.git(&["checkout", "-q", "main"]);
    write_crate(repo.root(), "1.0.1");
    let main = repo.commit("release 1.0.1");
    repo.git(&["update-ref", "refs/remotes/origin/main", &main]);
    repo.git(&["checkout", "-q", "next"]);
    repo
}

/// The check of a pull request into `next`.
pub(super) fn check_next(root: &Path) -> anyhow::Result<versions::Report> {
    versions::require_with(
        root,
        &load(root),
        Skip::None,
        &git::default_branch_candidates_from(Some("next")),
        &versions::stock_candidates(),
    )
}

/// Merging `main` into `next` brings 1.0.1 along, which `main` released.
#[test]
fn merging_main_into_next_is_not_a_hand_edit() {
    let suite = Suite::new("versions-merge-main-next");
    let repo = repo_with_next(&suite, "merge");
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    let report = check_next(repo.path()).unwrap();
    assert_eq!(report.rows[0].remote.as_deref(), Some("1.0.0"));
    assert_eq!(report.rows[0].released.as_deref(), Some("1.0.1"));
}

/// Typing the version `main` released, without its history, is a hand edit.
#[test]
fn a_hand_edit_on_next_fails() {
    let suite = Suite::new("versions-hand-edit-next");
    let repo = repo_with_next(&suite, "edit");
    write_crate(repo.root(), "1.0.1");
    let err = check_next(repo.path()).unwrap_err();
    assert!(
        format!("{err:#}").contains("demo 1.0.0 -> 1.0.1"),
        "{err:#}"
    );
}

/// Actions leaves `origin/HEAD` unset, so a default branch named `trunk`
/// resolves from the pull request's base for both merge-bases.
#[test]
fn a_pull_request_into_trunk_resolves_both_merge_bases() {
    let suite = Suite::new("versions-trunk-base");
    let repo = TestRepo::init(suite.scenario("trunk"));
    write_crate(repo.root(), "1.0.0");
    let sha = repo.commit("init");
    repo.git(&["remote", "add", "origin", ORIGIN]);
    repo.git(&["update-ref", "refs/remotes/origin/trunk", &sha]);
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_BASE_REF", "trunk")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn version_branch_cli_is_exempt() {
    let suite = Suite::new("versions-branch-cli");
    let repo = version_pr(&suite, "branch");
    repo.git(&["checkout", "-q", "-b", "verctl/release/main"]);
    let output = check_cmd(repo.path()).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("version-pr"), "{stdout}");
}

/// The version branch exempts the version step's changes and nothing else: a
/// version no fragment plans fails the content check there.
#[test]
fn a_hand_edit_on_the_version_branch_fails() {
    let suite = Suite::new("versions-hand-edit-branch");
    let repo = repo_with_origin_main(&suite, "branch", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    repo.git(&["checkout", "-q", "-b", "verctl/release/main"]);
    let output = check_cmd(repo.path()).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: the Version PR differs from what the version step writes at the merge-base
    in 1 place(s); run `ver bump --pr` to rewrite it:
    Cargo.toml: the version step does not write this file
    ");
}

/// The Changesets branch name is not a Version PR: a hand edit there
/// fails like anywhere else.
#[test]
fn old_version_packages_branch_is_not_exempt() {
    let suite = Suite::new("versions-old-branch");
    let repo = repo_with_origin_main(&suite, "old", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    repo.git(&["checkout", "-q", "-b", "version-packages"]);
    let output = check_cmd(repo.path()).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    versions	differ

    name	default	local
    demo	1.0.0	1.0.1

    error	manifest versions differ from the merge-base of the default branch (demo 1.0.0 -> 1.0.1); write a .changeset fragment instead of editing versions
    ");
}
