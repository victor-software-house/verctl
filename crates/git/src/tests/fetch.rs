use std::path::Path;

use anyhow::{Result, bail};
use verctl_test_support::{GitScenario, SnapshotScope, Suite, TestRepo, git};

use super::super::{FetchDefault, VersionCommit, tagged_commit};
use super::default_branch::{stock, track};
use super::{add_origin, fixture, version_line, write_version};

/// The proof as a pass or a failure: being off the branch fails too.
pub(super) fn prove(root: &Path, candidates: &[String]) -> Result<()> {
    match crate::prove_default_history(root, candidates)? {
        None => Ok(()),
        Some(off) => bail!(off),
    }
}

#[test]
fn ensure_origin_head_skips_fetch_when_the_ref_exists() {
    let suite = Suite::new("git-fetch");
    let (repo, sha) = fixture(&suite, "skip-fetch");
    repo.git(&["remote", "add", "origin", "https://127.0.0.1:1/nope.git"]);
    track(&repo, "main", &sha);
    crate::ensure_origin_head(repo.path(), "main", &FetchDefault::Origin).unwrap();
    assert_eq!(
        repo.git(&["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/main"
    );
}

#[test]
fn ensure_origin_head_fetches_a_missing_ref_from_origin() {
    let suite = Suite::new("git-fetch");
    let (upstream, _) = fixture(&suite, "upstream");
    let work = TestRepo::init(suite.scenario("work"));
    work.commit("local");
    let url = format!("file://{}", upstream.path().display());
    work.git(&["remote", "add", "origin", &url]);

    crate::ensure_origin_head(work.path(), "main", &FetchDefault::Origin).unwrap();
    work.git(&["rev-parse", "--verify", "refs/remotes/origin/main^{commit}"]);
    assert_eq!(
        work.git(&["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/main"
    );
}

#[test]
fn a_shallow_clone_gets_the_history_that_holds_the_tagged_commit() {
    let suite = Suite::new("git-fetch");
    let upstream = GitScenario::new(suite.scenario("upstream"))
        .step("start", "chore: start", |repo| {
            write_version(repo, "0.0.1");
        })
        .step("set", "chore(release): version packages", |repo| {
            write_version(repo, "0.0.2");
        })
        .step("later", "docs: later", |repo| {
            repo.file("README", "later\n");
        })
        .build();
    let set = upstream.sha("set");

    let parent = suite.scenario("clone");
    let url = format!("file://{}", upstream.path().display());
    git(
        parent.path(),
        &["clone", "-q", "--depth", "1", &url, "work"],
    );
    let work = parent.path().join("work");
    let manifest = work.join("Cargo.toml");
    let error = tagged_commit(&work, &manifest, set, &version_line).unwrap_err();
    insta::with_settings!({
        filters => vec![(r"\b[0-9a-f]{40}\b", "<sha>")],
    }, {
        insta::assert_snapshot!(format!("{error:#}"));
    });

    crate::ensure_full_history(&work, "main", &FetchDefault::Origin).unwrap();
    let found = tagged_commit(&work, &manifest, set, &version_line).unwrap();
    assert_eq!(
        found,
        Some(VersionCommit {
            sha: set.to_owned(),
            depth: 1,
        })
    );
}

#[test]
fn a_full_clone_is_not_fetched_again() {
    let suite = Suite::new("git-fetch");
    let (repo, _) = fixture(&suite, "full-clone");
    // An origin that does not exist: a fetch would fail.
    repo.git(&["remote", "add", "origin", "file:///nonexistent/verctl"]);
    crate::ensure_full_history(repo.path(), "main", &FetchDefault::Origin).unwrap();
}

/// The `actions/checkout` pull request case: a depth-1 fetch of
/// `refs/pull/1/merge`, no `origin/main`, and `main` moved on since the
/// merge ref was made. The merge-base is therefore HEAD's first parent,
/// instead of the tip.
#[test]
fn a_pull_request_merge_checkout_compares_against_its_merge_base() {
    let suite = Suite::new("git-merge-base");
    let upstream = TestRepo::init(suite.scenario("upstream"));
    write_version(&upstream, "0.0.1");
    upstream.commit("chore: start");
    write_version(&upstream, "0.0.2");
    upstream.commit("chore(release): version packages");
    upstream.checkout_new_branch("pr");
    upstream.file("README", "change\n");
    upstream.commit("docs: change");
    upstream.git(&["checkout", "-q", "--detach", "main"]);
    upstream.git(&["merge", "-q", "--no-ff", "pr", "-m", "Merge pr into main"]);
    upstream.git(&["update-ref", "refs/pull/1/merge", "HEAD"]);
    upstream.checkout("main");
    write_version(&upstream, "0.0.3");
    upstream.commit("chore(release): version packages");

    let work = TestRepo::init(suite.scenario("work"));
    let url = format!("file://{}", upstream.path().display());
    work.git(&["remote", "add", "origin", &url]);
    work.git(&[
        "fetch",
        "-q",
        "--depth=1",
        "origin",
        "+refs/pull/1/merge:refs/remotes/pull/1/merge",
    ]);
    work.git(&["checkout", "-q", "--detach", "refs/remotes/pull/1/merge"]);
    assert_eq!(work.git(&["rev-parse", "--is-shallow-repository"]), "true");

    let manifest = [Path::new("Cargo.toml")];
    let candidates = ["main".to_owned()];
    let error = crate::files_on_merge_base(work.path(), &manifest, &candidates).unwrap_err();
    assert!(
        format!("{error:#}").contains("fetch the default branch"),
        "{error:#}"
    );

    crate::ensure_comparable(work.path(), "main", &FetchDefault::Origin).unwrap();
    let files = crate::files_on_merge_base(work.path(), &manifest, &candidates).unwrap();
    let base = files[0].as_deref().expect("Cargo.toml at the merge-base");
    assert_eq!(version_line(base).as_deref(), Some("0.0.2"));
}

#[test]
fn a_full_clone_with_the_branch_is_not_fetched_for_a_comparison() {
    let suite = Suite::new("git-fetch");
    let (repo, sha) = fixture(&suite, "full-with-branch");
    // An origin that does not exist: a fetch would fail.
    repo.git(&["remote", "add", "origin", "file:///nonexistent/verctl"]);
    track(&repo, "main", &sha);
    crate::ensure_comparable(repo.path(), "main", &FetchDefault::Origin).unwrap();
}

#[test]
fn a_full_clone_without_the_branch_fetches_it_for_a_comparison() {
    let suite = Suite::new("git-fetch");
    let (upstream, tip) = fixture(&suite, "upstream");
    let work = TestRepo::init(suite.scenario("work"));
    work.commit("local");
    let url = format!("file://{}", upstream.path().display());
    work.git(&["remote", "add", "origin", &url]);

    crate::ensure_comparable(work.path(), "main", &FetchDefault::Origin).unwrap();
    assert_eq!(work.git(&["rev-parse", "refs/remotes/origin/main"]), tip);
}

#[test]
fn fetched_default_branch_keeps_parents_for_ancestry() {
    let suite = Suite::new("git-fetch");
    let upstream = TestRepo::init(suite.scenario("upstream"));
    upstream.commit("A");

    let work = TestRepo::init(suite.scenario("work"));
    let url = format!("file://{}", upstream.path().display());
    work.git(&["remote", "add", "origin", &url]);
    crate::ensure_origin_head(work.path(), "main", &FetchDefault::Origin).unwrap();
    let first = work.git(&["rev-parse", "refs/remotes/origin/main"]);
    work.git(&["update-ref", "--no-deref", "HEAD", &first]);

    upstream.file("b.txt", "b\n");
    upstream.commit("B");
    upstream.file("c.txt", "c\n");
    upstream.commit("C");

    work.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    work.git(&["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"]);
    crate::ensure_origin_head(work.path(), "main", &FetchDefault::Origin).unwrap();
    prove(work.path(), &stock()).unwrap();
}

/// Being off the branch is a finding instead of an error, and it names
/// both commits.
#[test]
fn head_off_default_history_fails() {
    let suite = Suite::new("git-default-history");
    let (repo, first) = fixture(&suite, "off-default");
    add_origin(&repo);
    track(&repo, "main", &first);
    repo.git(&["update-ref", "refs/heads/other", &first]);
    repo.git(&["symbolic-ref", "HEAD", "refs/heads/other"]);
    repo.file("extra.txt", "x\n");
    let head = repo.commit("ahead");
    let off = crate::prove_default_history(repo.path(), &stock())
        .expect("prove default history")
        .expect("expected off-default-branch mismatch");
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(&first, "<default>")
        .bind_to_scope();
    insta::assert_snapshot!(
        off,
        @"HEAD <head> is not an ancestor of the default branch at <default>"
    );
}

/// A shallow clone where `HEAD != upstream` fails closed as an unreadable
/// boundary instead of reporting HEAD as off the default branch.
#[test]
fn shallow_clone_refuses_default_history_proof_instead_of_reporting_off_branch() {
    let suite = Suite::new("git-shallow-proof");
    let upstream = GitScenario::new(suite.scenario("upstream"))
        .step("older", "chore: older", |repo| {
            repo.file("README", "v1\n");
        })
        .step("tip", "chore: tip", |repo| {
            repo.file("README", "v2\n");
        })
        .build();

    let parent = suite.scenario("clone");
    let url = format!("file://{}", upstream.path().display());
    git(
        parent.path(),
        &["clone", "-q", "--depth", "1", &url, "work"],
    );
    let work = parent.path().join("work");
    git(
        &work,
        &[
            "fetch",
            "-q",
            "--depth",
            "1",
            "origin",
            upstream.sha("older"),
        ],
    );
    git(
        &work,
        &["checkout", "-q", "--detach", upstream.sha("older")],
    );
    git(
        &work,
        &[
            "update-ref",
            "refs/remotes/origin/main",
            upstream.sha("tip"),
        ],
    );

    let error = crate::prove_default_history(&work, &stock()).unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"release cannot prove HEAD is on the default branch (need a full fetch, not a shallow clone)"
    );
}

#[test]
fn workflows_at_the_default_tip_match() {
    let suite = Suite::new("git-workflows");
    let built = GitScenario::new(suite.scenario("match"))
        .step("init", "init", |_| {})
        .step("release", "chore(release): version packages", |repo| {
            repo.file(".github/workflows/ci.yml", "on: push\n");
        })
        .step("tip", "docs: later", |repo| {
            repo.file("README", "later\n");
        })
        .build();
    add_origin(built.repo());
    track(built.repo(), "main", built.sha("tip"));
    built
        .repo()
        .git(&["update-ref", "--no-deref", "HEAD", built.sha("release")]);
    assert_eq!(crate::workflows_differ(built.path()).unwrap(), None);
}

/// A workflow changed on the default branch after the release commit, and
/// a repository with workflows on one side only, both differ.
#[test]
fn a_workflow_changed_since_the_release_commit_differs() {
    let suite = Suite::new("git-workflows");
    let built = GitScenario::new(suite.scenario("changed"))
        .step("init", "init", |_| {})
        .step("release", "chore(release): version packages", |repo| {
            repo.file(".github/workflows/ci.yml", "on: push\n");
        })
        .step("tip", "ci: run on pull requests", |repo| {
            repo.file(".github/workflows/ci.yml", "on: [push, pull_request]\n");
        })
        .build();
    let release = built.sha("release");
    let tip = built.sha("tip");
    add_origin(built.repo());
    track(built.repo(), "main", tip);
    built
        .repo()
        .git(&["update-ref", "--no-deref", "HEAD", release]);
    let differs = crate::workflows_differ(built.path())
        .expect("check workflows")
        .expect("expected workflow difference");
    let _guard = SnapshotScope::new()
        .literal(release, "<release>")
        .literal(tip, "<tip>")
        .bind_to_scope();
    insta::assert_snapshot!(
        differs,
        @".github/workflows/ at HEAD <release> differs from the default branch at <tip>"
    );

    let (bare, first) = fixture(&suite, "one-sided");
    add_origin(&bare);
    bare.file(".github/workflows/ci.yml", "on: push\n");
    let added = bare.commit("ci: add");
    track(&bare, "main", &added);
    bare.git(&["update-ref", "--no-deref", "HEAD", &first]);
    assert!(crate::workflows_differ(bare.path()).unwrap().is_some());
}

/// The publish job of a reusable workflow checks out the version commit,
/// while Actions runs the workflows of `GITHUB_SHA`.
/// So that commit's tree is the one compared when it names a commit, and
/// HEAD's when it does not.
#[test]
fn the_workflows_compared_are_those_of_the_run_commit() {
    let suite = Suite::new("git-workflows");
    let built = GitScenario::new(suite.scenario("run-commit"))
        .step("init", "init", |_| {})
        .step("release", "chore(release): version packages", |repo| {
            repo.file(".github/workflows/ci.yml", "on: push\n");
        })
        .step("tip", "ci: run on pull requests", |repo| {
            repo.file(".github/workflows/ci.yml", "on: [push, pull_request]\n");
        })
        .build();
    let release = built.sha("release");
    let tip = built.sha("tip");
    add_origin(built.repo());
    track(built.repo(), "main", tip);
    built
        .repo()
        .git(&["update-ref", "--no-deref", "HEAD", release]);

    assert_eq!(
        crate::workflows_differ_at(built.path(), Some(tip)).unwrap(),
        None
    );

    let _guard = SnapshotScope::new()
        .literal(release, "<release>")
        .literal(tip, "<tip>")
        .bind_to_scope();

    let at_head = crate::workflows_differ_at(built.path(), Some(&"0".repeat(40)))
        .expect("check workflows at unknown sha")
        .expect("expected workflow difference at HEAD");
    insta::assert_snapshot!(
        at_head,
        @".github/workflows/ at HEAD <release> differs from the default branch at <tip>"
    );
    let unset = crate::workflows_differ_at(built.path(), None)
        .expect("check workflows without sha")
        .expect("expected workflow difference at HEAD");
    insta::assert_snapshot!(
        unset,
        @".github/workflows/ at HEAD <release> differs from the default branch at <tip>"
    );

    let at_run = crate::workflows_differ_at(built.path(), Some(release))
        .expect("check workflows at release sha")
        .expect("expected workflow difference at GITHUB_SHA");
    insta::assert_snapshot!(
        at_run,
        @".github/workflows/ at GITHUB_SHA <release> differs from the default branch at <tip>"
    );
}
