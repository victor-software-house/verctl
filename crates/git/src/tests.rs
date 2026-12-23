mod changes;
mod commit;
mod default_branch;
mod fetch;
mod signing;
mod smart_http;
mod staging;
mod tags;

use std::path::Path;

use indoc::formatdoc;
use verctl_test_support::{
    BuiltRepo, GitScenario, SnapshotScope, Suite, TestRepo, fixtures, fragment as demo_fragment,
};

use super::{AddedBy, added_by, added_by_from, candidate_deletions, file_at, origin_url};

/// The version a `VERSION` fixture contains, or `None` for an empty file.
fn version_file(raw: &str) -> Option<String> {
    let version = raw.trim();
    (!version.is_empty()).then(|| version.to_owned())
}

/// A fragment that bumps `demo` by `bump`, with `summary` as its body.
fn fragment(bump: &str, summary: &str) -> String {
    demo_fragment("demo", bump, summary)
}

/// A stable release, then two candidates that each consume one fragment,
/// with a stray fragment added and deleted between them by commits that
/// set no version. Materialized from `tests/fixtures/two-candidates/`.
fn two_candidates<'suite>(suite: &'suite Suite, name: &str) -> BuiltRepo<'suite> {
    fixtures!("two-candidates").git_repo(suite.scenario(name))
}

#[test]
fn candidate_deletions_lists_what_each_candidate_consumed_since_stable() {
    let suite = Suite::new("git-candidates");
    let built = two_candidates(&suite, "consumed");
    let first_parent = built.sha("03-add-one");
    let deleted = candidate_deletions(
        built.path(),
        &built.path().join("VERSION"),
        &version_file,
        &built.path().join(".changeset"),
    )
    .unwrap();
    let names: Vec<(String, String)> = deleted
        .iter()
        .map(|file| {
            (
                file.path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                file.text.clone(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            ("two.md".to_owned(), fragment("minor", "Two.")),
            ("one.md".to_owned(), fragment("patch", "One.")),
        ]
    );
    assert_eq!(deleted[1].parent, first_parent);
    assert_eq!(deleted[1].path, built.path().join(".changeset/one.md"));
}

#[test]
fn candidate_deletions_is_empty_on_a_stable_head() {
    let suite = Suite::new("git-candidates");
    let built = two_candidates(&suite, "stable-head");
    built.repo().file("VERSION", "0.8.2\n");
    built.repo().commit("chore: release demo 0.8.2 (#8)");
    assert_eq!(
        candidate_deletions(
            built.path(),
            &built.path().join("VERSION"),
            &version_file,
            &built.path().join(".changeset"),
        )
        .unwrap(),
        []
    );
}

#[test]
fn added_by_from_resolves_a_fragment_deleted_at_head() {
    let suite = Suite::new("git-candidates");
    let built = two_candidates(&suite, "added-by-from");
    let added = built.sha("03-add-one");
    let path = built.path().join(".changeset/one.md");
    assert_eq!(added_by(built.path(), &path).unwrap(), None);
    assert_eq!(
        added_by_from(built.path(), &path, added).unwrap(),
        Some(AddedBy {
            sha: added.to_owned(),
            subject: "fix: one (#2)".to_owned(),
        })
    );
}

/// A stable section built from a shallow clone would leave out the
/// candidates below its boundary, so the walk fails and names the commit.
#[test]
fn candidate_deletions_fails_at_a_shallow_boundary() {
    let suite = Suite::new("git-candidates");
    let built = two_candidates(&suite, "shallow");
    let boundary = built.repo().git(&["rev-parse", "HEAD~2"]);
    built.repo().file(".git/shallow", format!("{boundary}\n"));
    let error = candidate_deletions(
        built.path(),
        &built.path().join("VERSION"),
        &version_file,
        &built.path().join(".changeset"),
    )
    .unwrap_err()
    .to_string();
    let _guard = SnapshotScope::new()
        .literal(&boundary, "<boundary>")
        .bind_to_scope();
    insta::assert_snapshot!(error, @"cannot read the candidates before commit <boundary>: the clone is shallow; fetch the full history, or set VERCTL_DEFAULT_BRANCH so verctl fetches it");
}

/// The paths of every blob in the commit `sha`.
fn tree_names(repo: &TestRepo<'_>, sha: &str) -> Vec<String> {
    repo.git(&["ls-tree", "-r", "--name-only", sha])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn version_line(raw: &str) -> Option<String> {
    raw.lines()
        .find_map(|line| line.strip_prefix("version = "))
        .map(|version| version.trim_matches('"').to_owned())
}

fn write_version(repo: &TestRepo<'_>, version: &str) {
    repo.file(
        "Cargo.toml",
        formatdoc! {r#"
            [package]
            name = "demo"
            version = "{version}"
        "#},
    );
}

#[test]
fn file_at_reads_a_file_at_a_commit_and_nothing_before_it() {
    let suite = Suite::new("git-file-at");
    let built = GitScenario::new(suite.scenario("reads"))
        .step("before", "chore: start", |repo| {
            repo.file("README", "start\n");
        })
        .step("added", "chore: add the config", |repo| {
            repo.file(".ctl/ver.yaml", "packages: []\n");
        })
        .step("changed", "chore: change the config", |repo| {
            repo.file(".ctl/ver.yaml", "packages: [later]\n");
        })
        .step("removed", "chore: remove legacy directory", |repo| {
            repo.remove(".ctl");
        })
        .build();
    let before = built.sha("before");
    let added = built.sha("added");
    let path = Path::new(".ctl/ver.yaml");
    assert_eq!(
        file_at(built.path(), added, path).unwrap().as_deref(),
        Some("packages: []\n")
    );
    assert_eq!(file_at(built.path(), before, path).unwrap(), None);

    let abs_legacy = built.path().join(".ctl/ver.yaml");
    assert_eq!(
        file_at(built.path(), added, &abs_legacy)
            .unwrap()
            .as_deref(),
        Some("packages: []\n")
    );
    assert_eq!(file_at(built.path(), before, &abs_legacy).unwrap(), None);
}

#[test]
fn added_by_names_the_commit_that_added_the_file() {
    let suite = Suite::new("git-added-by");
    let built = GitScenario::new(suite.scenario("linear"))
        .step("start", "chore: start", |repo| {
            repo.file("README", "start\n");
        })
        .step("added", "fix: the parser (#12)", |repo| {
            repo.file("fix.md", "Fix.\n");
        })
        .step("later", "docs: later", |repo| {
            repo.file("README", "later\n");
        })
        .build();
    assert_eq!(
        added_by(built.path(), &built.path().join("fix.md")).unwrap(),
        Some(AddedBy {
            sha: built.sha("added").to_owned(),
            subject: "fix: the parser (#12)".into(),
        })
    );
}

/// Write a merge commit whose tree matches the current working tree, with
/// parents `first` and `second`, and reset HEAD to it.
fn commit_merge(repo: &TestRepo<'_>, first: &str, second: &str, message: &str) -> String {
    repo.git(&["add", "-A"]);
    let tree = repo.git(&["write-tree"]);
    let merge = repo.git(&[
        "commit-tree",
        &tree,
        "-p",
        first,
        "-p",
        second,
        "-m",
        message,
    ]);
    repo.git(&["reset", "-q", "--hard", &merge]);
    merge
}

/// A fragment that reached HEAD through a merge commit names the commit
/// that added it on the merged branch, instead of the merge.
#[test]
fn added_by_follows_a_merge_to_the_commit_that_added_the_file() {
    let suite = Suite::new("git-added-by");
    let repo = TestRepo::init(suite.scenario("follows-merge"));
    repo.file("README", "start\n");
    let base = repo.commit("chore: start");
    repo.file("fix.md", "Fix.\n");
    let side = repo.commit("fix: the parser (#12)");
    repo.git(&["reset", "-q", "--hard", &base]);
    repo.file("README", "later\n");
    let main = repo.commit("docs: later (#13)");
    repo.file("fix.md", "Fix.\n");
    commit_merge(&repo, &main, &side, "feat: release next (#14)");
    assert_eq!(
        added_by(repo.path(), &repo.path().join("fix.md")).unwrap(),
        Some(AddedBy {
            sha: side,
            subject: "fix: the parser (#12)".into(),
        })
    );
}

/// A merge titled with its pull request is named when the branch commit
/// that added the file names none. Merge-commit repositories thus keep
/// their pull request links.
#[test]
fn added_by_names_a_titled_merge_over_an_unnamed_branch_commit() {
    let suite = Suite::new("git-added-by");
    let repo = TestRepo::init(suite.scenario("titled-merge"));
    repo.file("README", "start\n");
    let base = repo.commit("chore: start");
    repo.file("fix.md", "Fix.\n");
    let side = repo.commit("wip");
    repo.git(&["reset", "-q", "--hard", &base]);
    repo.file("fix.md", "Fix.\n");
    let merge = commit_merge(&repo, &base, &side, "fix: the parser (#12)");
    assert_eq!(
        added_by(repo.path(), &repo.path().join("fix.md")).unwrap(),
        Some(AddedBy {
            sha: merge,
            subject: "fix: the parser (#12)".into(),
        })
    );
}

/// A later pull request that only edits a fragment keeps the link to the
/// one that added it. The walk follows the file, not its content, so an
/// edit through a titled merge or a squash leaves the adding merge named.
#[test]
fn added_by_keeps_the_adding_pull_request_after_an_edit() {
    let suite = Suite::new("git-added-by");
    let repo = TestRepo::init(suite.scenario("after-edit"));
    repo.file("README", "start\n");
    let base = repo.commit("chore: start");
    repo.file("fix.md", "Fix.\n");
    let side = repo.commit("wip");
    repo.git(&["reset", "-q", "--hard", &base]);
    repo.file("fix.md", "Fix.\n");
    let added = commit_merge(&repo, &base, &side, "fix: the parser (#12)");
    repo.file("fix.md", "Fix, reworded.\n");
    let edit = repo.commit("docs: reword the fix");
    repo.git(&["reset", "-q", "--hard", &added]);
    repo.file("fix.md", "Fix, reworded.\n");
    commit_merge(&repo, &added, &edit, "docs: reword the fix (#13)");
    repo.file("fix.md", "Fix, reworded again.\n");
    repo.commit("docs: reword the fix again (#14)");
    assert_eq!(
        added_by(repo.path(), &repo.path().join("fix.md")).unwrap(),
        Some(AddedBy {
            sha: added,
            subject: "fix: the parser (#12)".into(),
        })
    );
}

/// A shallow clone ends at a commit git reports as parentless. When the
/// adding commit lies beyond it, naming the boundary would be wrong.
#[test]
fn added_by_names_nothing_past_a_shallow_boundary() {
    let suite = Suite::new("git-added-by");
    let built = GitScenario::new(suite.scenario("shallow"))
        .step("added", "fix: the parser (#12)", |repo| {
            repo.file("fix.md", "Fix.\n");
        })
        .step("boundary", "docs: later (#13)", |repo| {
            repo.file("README", "later\n");
        })
        .build();
    let boundary = built.sha("boundary");
    built.repo().file(".git/shallow", format!("{boundary}\n"));
    assert_eq!(
        built.repo().git(&["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    assert_eq!(
        added_by(built.path(), &built.path().join("fix.md")).unwrap(),
        None
    );
}

#[test]
fn origin_url_from_discovered_repo() {
    let suite = Suite::new("git-origin");
    let repo = TestRepo::init(suite.scenario("origin-url"));
    add_origin(&repo);
    repo.commit("init");
    assert_eq!(
        origin_url(repo.path()).unwrap(),
        "https://github.com/victor-software-house/verctl.git"
    );
}

#[test]
fn fetch_one_branch_does_not_set_depth() {
    assert!(
        !include_str!("remote.rs").contains("opts.depth"),
        "a depth-limited fetch leaves the tip parentless so graph_descendant_of cannot prove ancestry"
    );
}

#[test]
fn configured_default_branch_is_only_verctl_default_branch() {
    let start = include_str!("remote.rs")
        .find("pub fn configured_default_branch")
        .expect("configured_default_branch");
    let rest = &include_str!("remote.rs")[start..];
    let end = rest
        .find("pub fn ensure_origin_head")
        .expect("ensure_origin_head");
    let body = &rest[..end];
    let leaked: Vec<&str> = ["GITHUB_BASE_REF", "env_base_ref"]
        .into_iter()
        .filter(|name| body.contains(name))
        .collect();
    assert!(leaked.is_empty(), "unexpected refs {leaked:?}: {body}");
}

fn fixture<'suite>(suite: &'suite Suite, name: &str) -> (TestRepo<'suite>, String) {
    let repo = TestRepo::init(suite.scenario(name));
    let sha = repo.commit("init");
    (repo, sha)
}

fn add_origin(repo: &TestRepo<'_>) {
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/victor-software-house/verctl.git",
    ]);
}
