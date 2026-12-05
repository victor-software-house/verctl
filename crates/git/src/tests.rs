use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use indoc::{formatdoc, indoc};
use rstest::rstest;
use tokio::task;
use verctl_core::repo::Repo;
use verctl_test_support::{
    BuiltRepo, GitScenario, SnapshotScope, Suite, TestRepo, fragment as demo_fragment, git,
};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::{
    AddedBy, VersionCommit, added_by, added_by_from, candidate_deletions, file_at, origin_url,
    tagged_commit,
};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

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
    GitScenario::from_numbered_dir(suite.scenario(name), fixtures_dir().join("two-candidates"))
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
fn a_tag_on_a_later_commit_at_the_same_version_is_the_release() {
    let suite = Suite::new("git-tags");
    let built = GitScenario::new(suite.scenario("later-same-version"))
        .step("set", "chore(release): version packages (#9)", |repo| {
            write_version(repo, "0.4.6");
        })
        .step("later", "docs: later", |repo| {
            repo.file("README", "later\n");
        })
        .step("head", "docs: head", |repo| {
            repo.file("README", "head\n");
        })
        .build();
    let manifest = built.path().join("Cargo.toml");
    let later = built.sha("later");
    let set = built.sha("set");
    let found = tagged_commit(built.path(), &manifest, later, &version_line).unwrap();
    assert_eq!(
        found,
        Some(VersionCommit {
            sha: later.to_owned(),
            depth: 1,
        })
    );
    assert!(
        tagged_commit(built.path(), &manifest, set, &version_line)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_tag_on_a_commit_at_another_version_is_not_the_release() {
    let suite = Suite::new("git-tags");
    let built = GitScenario::new(suite.scenario("another-version"))
        .step("older", "chore: start", |repo| {
            write_version(repo, "0.4.5");
        })
        .step("current", "chore(release): version packages (#9)", |repo| {
            write_version(repo, "0.4.6");
        })
        .build();
    let manifest = built.path().join("Cargo.toml");
    assert_eq!(
        tagged_commit(built.path(), &manifest, built.sha("older"), &version_line).unwrap(),
        None
    );
    assert_eq!(
        tagged_commit(built.path(), &manifest, &"0".repeat(40), &version_line).unwrap(),
        None
    );
}

/// An app's `project.yml`, whose `MARKETING_VERSION` line carried its
/// version before the version moved to a `VERSION` file.
fn write_project(repo: &TestRepo<'_>, version: &str) {
    repo.file(
        "project.yml",
        formatdoc! {r#"
            name: Demo
            targets:
              Demo:
                settings:
                  base:
                    MARKETING_VERSION: "{version}"
        "#},
    );
}

/// An app released at `0.0.16` from `project.yml`, then versioned through
/// a new `VERSION` file at the same version.
fn released_before_the_version_file<'suite>(suite: &'suite Suite, name: &str) -> BuiltRepo<'suite> {
    GitScenario::new(suite.scenario(name))
        .step("released", "chore(release): version packages", |repo| {
            write_project(repo, "0.0.16");
        })
        .step(
            "version-file",
            "chore: version the app through a VERSION file",
            |repo| {
                repo.file("VERSION", "0.0.16\n");
            },
        )
        .build()
}

/// A release commit beside `main`, made before `main` gained its
/// `VERSION` file at `0.0.16`. HEAD is `main`, which contains the release
/// commit only once [`keep_merged`] merges it.
fn released_beside_the_version_file<'suite>(
    suite: &'suite Suite,
    name: &str,
) -> (TestRepo<'suite>, String) {
    let repo = TestRepo::init(suite.scenario(name));
    write_project(&repo, "0.0.16");
    let start = repo.commit("chore: start");
    repo.git(&["checkout", "-q", "--detach", &start]);
    repo.file("publish.yml", "published\n");
    let released = repo.commit("ci: publish");
    repo.checkout("main");
    repo.file("VERSION", "0.0.16\n");
    repo.commit("chore: version the app through a VERSION file");
    (repo, released)
}

/// Merge `sha` into HEAD as its second parent, keeping HEAD's tree, as a
/// forkctl append publish does.
fn keep_merged(repo: &TestRepo<'_>, sha: &str) {
    repo.git(&[
        "merge",
        "-q",
        "-s",
        "ours",
        "-m",
        "forkctl: keep published history",
        sha,
    ]);
}

#[test]
fn a_tag_on_a_commit_before_the_version_file_existed_is_the_release() {
    let suite = Suite::new("git-tags");
    let built = released_before_the_version_file(&suite, "before-version-file");
    let released = built.sha("released");
    let found = tagged_commit(
        built.path(),
        &built.path().join("VERSION"),
        released,
        &version_file,
    )
    .unwrap();
    assert_eq!(
        found,
        Some(VersionCommit {
            sha: released.to_owned(),
            depth: 1,
        })
    );
}

#[test]
fn a_merged_tag_on_a_commit_before_the_version_file_existed_is_the_release() {
    let suite = Suite::new("git-tags");
    let (repo, released) = released_beside_the_version_file(&suite, "merged-before-version-file");
    keep_merged(&repo, &released);
    let found = tagged_commit(
        repo.path(),
        &repo.path().join("VERSION"),
        &released,
        &version_file,
    )
    .unwrap();
    assert_eq!(
        found,
        Some(VersionCommit {
            sha: released,
            depth: 0,
        })
    );
}

#[test]
fn an_unreached_tag_before_the_version_file_existed_is_not_the_release() {
    let suite = Suite::new("git-tags");
    let (repo, released) =
        released_beside_the_version_file(&suite, "unreached-before-version-file");
    let found = tagged_commit(
        repo.path(),
        &repo.path().join("VERSION"),
        &released,
        &version_file,
    )
    .unwrap();
    assert_eq!(found, None);
}

#[test]
fn a_tag_on_a_commit_with_a_directory_at_the_version_path_is_not_the_release() {
    let suite = Suite::new("git-tags");
    let built = GitScenario::new(suite.scenario("dir-at-version-path"))
        .step("tagged", "chore: a directory at the path", |repo| {
            repo.file("VERSION/README", "a directory\n");
        })
        .step(
            "version-file",
            "chore: version the app through a VERSION file",
            |repo| {
                repo.remove("VERSION").file("VERSION", "0.0.16\n");
            },
        )
        .build();
    let found = tagged_commit(
        built.path(),
        &built.path().join("VERSION"),
        built.sha("tagged"),
        &version_file,
    )
    .unwrap();
    assert_eq!(found, None);
}

/// A history in the shape a forkctl append publish leaves. `set` starts at
/// `0.0.1`, and `published` follows it with a workflow change. Then the
/// branch is rewritten from `set` and merged back with `published` as the
/// second parent, keeping the rewritten tree. `published_version` is the
/// version `published` carries. Returns the repo and `published`.
fn rewritten_and_merged_back<'suite>(
    suite: &'suite Suite,
    name: &str,
    published_version: &str,
) -> (TestRepo<'suite>, String) {
    let repo = TestRepo::init(suite.scenario(name));
    write_version(&repo, "0.0.1");
    repo.file("publish.yml", "one\n");
    let set = repo.commit("chore: start");
    write_version(&repo, published_version);
    repo.file("publish.yml", "two\n");
    let published = repo.commit("ci: publish");
    repo.git(&["checkout", "-q", "--detach", &set]);
    repo.file("publish.yml", "three\n");
    repo.commit("ci: rewritten publish");
    keep_merged(&repo, &published);
    (repo, published)
}

#[test]
fn a_tag_on_a_merged_commit_at_the_same_version_is_the_release() {
    let suite = Suite::new("git-tags");
    let (repo, published) = rewritten_and_merged_back(&suite, "merged-same-version", "0.0.1");
    assert_ne!(
        repo.git(&["rev-parse", "HEAD^1:publish.yml"]),
        repo.git(&["rev-parse", &format!("{published}:publish.yml")]),
        "the first-parent commit at the same version changes another file"
    );
    let found = tagged_commit(
        repo.path(),
        &repo.path().join("Cargo.toml"),
        &published,
        &version_line,
    )
    .unwrap();
    assert_eq!(
        found,
        Some(VersionCommit {
            sha: published,
            depth: 0,
        })
    );
}

#[test]
fn a_tag_merged_several_commits_below_head_takes_the_depth_of_the_merge() {
    let suite = Suite::new("git-tags");
    let (repo, published) = rewritten_and_merged_back(&suite, "merged-below-head", "0.0.1");
    for later in 1..=5 {
        repo.file("README", format!("later {later}\n"));
        repo.commit(&format!("docs: later {later}"));
    }
    let found = tagged_commit(
        repo.path(),
        &repo.path().join("Cargo.toml"),
        &published,
        &version_line,
    )
    .unwrap();
    assert_eq!(
        found,
        Some(VersionCommit {
            sha: published,
            depth: 5,
        })
    );
}

#[test]
fn a_tag_on_a_merged_commit_at_another_version_is_not_the_release() {
    let suite = Suite::new("git-tags");
    let (repo, published) = rewritten_and_merged_back(&suite, "merged-other-version", "0.0.2");
    assert_eq!(
        tagged_commit(
            repo.path(),
            &repo.path().join("Cargo.toml"),
            &published,
            &version_line,
        )
        .unwrap(),
        None
    );
}

#[test]
fn a_tag_on_a_commit_head_does_not_contain_is_not_the_release() {
    let suite = Suite::new("git-tags");
    let repo = TestRepo::init(suite.scenario("abandoned"));
    write_version(&repo, "0.0.1");
    let set = repo.commit("chore: start");
    repo.file("publish.yml", "two\n");
    let abandoned = repo.commit("ci: publish");
    repo.git(&["checkout", "-q", "--detach", &set]);
    repo.file("publish.yml", "three\n");
    repo.commit("ci: rewritten publish");
    assert_eq!(
        tagged_commit(
            repo.path(),
            &repo.path().join("Cargo.toml"),
            &abandoned,
            &version_line,
        )
        .unwrap(),
        None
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
fn empty_paths_do_not_switch_head() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("empty-paths"));
    repo.commit("init");
    let before = repo.git(&["symbolic-ref", "HEAD"]);
    let repo_id = Repo {
        owner: "victor-software-house".into(),
        name: "verctl".into(),
    };
    let out = super::commit_branch_and_push(
        repo.path(),
        "verctl/release/main",
        "chore",
        "unused",
        &repo_id,
        &[],
    )
    .unwrap();
    assert_eq!(out, super::PushOutcome::Empty);
    assert_eq!(repo.git(&["symbolic-ref", "HEAD"]), before);
}

const SIMPLE_CARGO: &str = indoc! {r#"
    [package]
    version = "1.0.0"
"#};

#[test]
fn unexpected_dirty_fails_unless_globbed() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("dirty-glob"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("secret.env", "TOKEN=leak\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let err = super::assert_only_allowed(repo.path(), &allowed, &[], super::IgnoredFiles::Skip)
        .unwrap_err();
    assert!(format!("{err:#}").contains("secret.env"), "{err:#}");
    let staged = super::assert_only_allowed(
        repo.path(),
        &allowed,
        &["*.env".into()],
        super::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("secret.env"), "{staged:?}");
}

#[test]
fn stage_glob_collects_a_deleted_file() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("deleted-glob"));
    repo.file("Cargo.lock", "old\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.remove("Cargo.lock");
    let staged = super::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["Cargo.lock".into()],
        super::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("Cargo.lock"), "{staged:?}");
    assert!(!repo.root().exists("Cargo.lock"));
}

#[test]
fn stage_glob_collects_files_under_a_tree_not_the_directory() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("tree-glob"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("src/lib.rs", "fn x() {}\n");
    let staged = super::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["src/**".into()],
        super::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("src/lib.rs"), "{staged:?}");
    assert!(!staged.iter().any(|path| path.ends_with("src")));
}

#[test]
fn ignored_workdir_paths_are_not_unexpected() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-workdir"));
    repo.file(".gitignore", "/target\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("target/debug/verctl", "bin\n");
    super::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &[],
        super::IgnoredFiles::Skip,
    )
    .unwrap();
}

#[test]
fn stage_ignored_opt_in_collects_gitignored_files() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-opt-in"));
    repo.file(".gitignore", "/generated.rs\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("generated.rs", "gen\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let off = super::assert_only_allowed(
        repo.path(),
        &allowed,
        &["generated.rs".into()],
        super::IgnoredFiles::Skip,
    )
    .unwrap();
    assert!(off.is_empty(), "{off:?}");
    let on = super::assert_only_allowed(
        repo.path(),
        &allowed,
        &["generated.rs".into()],
        super::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(on.len(), 1);
    assert!(on[0].ends_with("generated.rs"), "{on:?}");
}

#[test]
fn stage_ignored_recurses_a_gitignored_directory() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-dir"));
    repo.file(".gitignore", "/dist\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("dist/out.js", "ok\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let staged = super::assert_only_allowed(
        repo.path(),
        &allowed,
        &["dist/**".into()],
        super::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("dist/out.js"), "{staged:?}");
}

#[test]
fn stage_ignored_pathspec_does_not_collect_other_ignored_trees() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-pathspec"));
    repo.file(
        ".gitignore",
        indoc! {"
            /dist
            /target
        "},
    )
    .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("dist/out.js", "ok\n")
        .file("target/debug/verctl", "bin\n")
        .file("target/CACHEDIR.TAG", "tag\n");
    let staged = super::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["dist/**".into()],
        super::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(staged.len(), 1, "{staged:?}");
    assert!(staged[0].ends_with("dist/out.js"), "{staged:?}");
    assert!(
        !staged
            .iter()
            .any(|path| path.to_string_lossy().contains("target")),
        "{staged:?}"
    );
}

#[test]
fn write_commit_on_branch_removes_a_deleted_staged_path() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("deleted-staged"));
    repo.file("Cargo.lock", "old\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.remove("Cargo.lock");
    let staged = super::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["Cargo.lock".into()],
        super::IgnoredFiles::Skip,
    )
    .unwrap();
    let oid = write_commit(repo.path(), &staged).expect("deletion should commit");
    let names = tree_names(&repo, &oid);
    assert!(!names.iter().any(|name| name == "Cargo.lock"), "{names:?}");
    assert!(names.iter().any(|name| name == "Cargo.toml"), "{names:?}");
}

#[test]
fn commit_only_lists_given_paths() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("only-given"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    let parent = repo.commit("init");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            version = "1.0.1"
        "#},
    )
    .file("secret.env", "TOKEN=leak\n");
    let oid = write_commit(repo.path(), &[repo.path().join("Cargo.toml")]).expect("commit");
    let names = tree_names(&repo, &oid);
    assert!(names.iter().any(|name| name == "Cargo.toml"), "{names:?}");
    assert!(!names.iter().any(|name| name == "secret.env"), "{names:?}");
    assert_eq!(repo.head(), parent);
}

#[test]
fn dotted_relative_paths_stage() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("dotted-rel"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            version = "1.0.1"
        "#},
    );
    let oid =
        write_commit(repo.path(), &[Path::new("./Cargo.toml").to_path_buf()]).expect("commit");
    let names = tree_names(&repo, &oid);
    assert!(names.iter().any(|name| name == "Cargo.toml"), "{names:?}");
}

/// The push's credential helper hands the server `x-access-token` and the
/// token, and a rejected push reports an error without the token.
#[tokio::test]
async fn push_keeps_the_token_out_of_the_error() {
    let server = MockServer::start().await;
    Mock::given(matchers::any())
        .respond_with(
            ResponseTemplate::new(401).insert_header("WWW-Authenticate", r#"Basic realm="git""#),
        )
        .mount(&server)
        .await;
    let suite = Suite::new("git-push");
    let (repo, _) = fixture(&suite, "redacted");
    repo.branch("verctl/release/main");
    let git_dir = repo.path().join(".git");
    let url = format!("{}/owner/repo.git", server.uri());
    let token = "verctl-push-token-5f3a9c";
    let error =
        task::spawn_blocking(move || super::push(&git_dir, &url, "verctl/release/main", token))
            .await
            .unwrap()
            .unwrap_err();
    let message = format!("{error:#}");
    assert!(!message.contains(token), "{message}");
    let expected = format!("Basic {}", base64(&format!("x-access-token:{token}")));
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.iter().any(|request| {
            request
                .headers
                .get("authorization")
                .is_some_and(|value| value.as_bytes() == expected.as_bytes())
        }),
        "no request carried the token as Basic credentials"
    );
}

/// Standard base64 with padding, enough to spell an HTTP Basic header.
fn base64(text: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let bytes = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let joined = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                let sextet = (joined >> (18 - 6 * index)) & 0x3f;
                out.push(char::from(ALPHABET[usize::try_from(sextet).unwrap()]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A file under a `text` attribute is stored with line feed (LF) endings,
/// as `git add` stores it, whatever the working tree contains.
#[test]
fn the_commit_applies_clean_filters() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("clean-filters"));
    repo.file(".gitattributes", "*.md text\n")
        .file("CHANGELOG.md", "old\n");
    repo.commit("init");
    repo.file("CHANGELOG.md", "a\r\nb\r\n");
    let oid = write_commit(repo.path(), &[repo.path().join("CHANGELOG.md")]).expect("commit");
    let blob = format!("{oid}:CHANGELOG.md");
    assert_eq!(
        repo.git(&["cat-file", "-p", &blob]),
        indoc! {"
            a
            b"}
    );
}

/// A configured `user.name` and `user.email` sign the Version PR commit
/// and its reflog entry; the fallback identity fills in only when git
/// config names none.
#[test]
fn a_configured_identity_wins_over_the_fallback() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("configured-identity"));
    repo.git(&["config", "user.name", "Configured Name"]);
    repo.git(&["config", "user.email", "configured@example.com"]);
    repo.file("Cargo.toml", "version = 1\n");
    repo.commit("init");
    repo.file("Cargo.toml", "version = 2\n");
    let oid = write_commit(repo.path(), &[repo.path().join("Cargo.toml")]).expect("commit");
    let configured = "Configured Name <configured@example.com>";
    assert_eq!(
        repo.git(&["log", "-1", "--format=%an <%ae>|%cn <%ce>", &oid]),
        format!("{configured}|{configured}")
    );
    assert_eq!(
        repo.git(&[
            "log",
            "-g",
            "-1",
            "--format=%gn <%ge>",
            "refs/heads/verctl/release/main",
        ]),
        configured
    );
}

/// `version --pr` runs from the repository root and finds it as `.`, and
/// gix then reports `.` as the workdir, which no path strips. The commit
/// resolves the workdir absolute first. The test binary runs in this
/// crate's checkout, which is that root.
#[test]
fn a_workdir_found_from_dot_resolves_paths() {
    let repo = super::discover(Path::new(".")).unwrap();
    let workdir = super::absolute_workdir(&repo).unwrap();
    assert!(workdir.is_absolute(), "{}", workdir.display());
    assert_eq!(
        super::workdir_rel(&workdir, Path::new("./Cargo.toml")).unwrap(),
        Path::new("Cargo.toml")
    );
}

/// A checkout reached through a symlink has a workdir spelled through the
/// link, while the dirty-path check returns canonical paths; both resolve.
#[cfg(unix)]
#[test]
fn a_symlinked_workdir_takes_canonical_paths() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("real"));
    repo.file("Cargo.toml", "version = 1\n");
    repo.commit("init");
    repo.file("Cargo.toml", "version = 2\n");
    let links = suite.scenario("links");
    let link = links.path().join("checkout");
    symlink(repo.path(), &link).unwrap();
    let canonical = repo.path().canonicalize().unwrap().join("Cargo.toml");
    let workdir = super::absolute_workdir(&super::discover(&link).unwrap()).unwrap();
    assert_eq!(
        super::workdir_rel(&workdir, &canonical).unwrap(),
        Path::new("Cargo.toml")
    );
    assert_eq!(
        super::workdir_rel(&workdir, &link.join("Cargo.toml")).unwrap(),
        Path::new("Cargo.toml")
    );
}

/// Writes the Version PR commit of `paths` the way `commit_branch_and_push`
/// does, and returns its SHA.
fn write_commit(dir: &Path, paths: &[PathBuf]) -> Option<String> {
    let repo = super::discover(dir).unwrap();
    let workdir = super::absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    super::write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore",
        paths,
    )
    .unwrap()
    .map(|id| id.to_string())
}

fn stock() -> Vec<String> {
    super::candidate_names(None)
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

fn track(repo: &TestRepo<'_>, name: &str, sha: &str) {
    repo.git(&["update-ref", &format!("refs/remotes/origin/{name}"), sha]);
}

fn set_origin_head(repo: &TestRepo<'_>, name: &str) {
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        &format!("refs/remotes/origin/{name}"),
    ]);
}

/// The proof as a pass or a failure: being off the branch fails too.
fn prove(root: &Path, candidates: &[String]) -> Result<()> {
    match super::prove_default_history(root, candidates)? {
        None => Ok(()),
        Some(off) => bail!(off),
    }
}

#[rstest]
#[case(None, &["main", "master"][..])]
#[case(Some(""), &["main", "master"][..])]
#[case(Some("   "), &["main", "master"][..])]
#[case(Some("trunk"), &["trunk", "main", "master"][..])]
#[case(Some("main"), &["main", "master"][..])]
#[case(Some("release/1.0"), &["release/1.0", "main", "master"][..])]
fn candidate_names_are_base_ref_then_main_master(
    #[case] base_ref: Option<&str>,
    #[case] expected: &[&str],
) {
    assert_eq!(super::candidate_names(base_ref), expected);
}

#[test]
fn no_repository_refuses() {
    let suite = Suite::new("git-default-history");
    let dir = suite.scenario("no-repo");
    let err = prove(dir.path(), &stock()).unwrap_err();
    let _guard = SnapshotScope::new()
        .path(dir.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{err:#}"), @"release cannot prove HEAD is on the default branch: no git repository covers <root>");
}

#[test]
fn no_head_commit_refuses() {
    let suite = Suite::new("git-default-history");
    let repo = TestRepo::init(suite.scenario("no-head"));
    let err = prove(repo.path(), &stock()).unwrap_err();
    assert!(format!("{err:#}").contains("HEAD has no commit"), "{err:#}");
}

#[test]
fn a_missing_origin_refuses() {
    let suite = Suite::new("git-default-history");
    let (repo, _) = fixture(&suite, "no-origin");
    let err = prove(repo.path(), &stock()).unwrap_err();
    assert!(format!("{err:#}").contains("no `origin` remote"), "{err:#}");
}

#[test]
fn head_on_origin_main_is_ok() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "origin-main");
    add_origin(&repo);
    track(&repo, "main", &sha);
    prove(repo.path(), &stock()).unwrap();
}

#[test]
fn head_sha_is_the_peeled_head_commit() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "head-sha");
    assert_eq!(super::head_sha(repo.path()).unwrap(), sha);
}

#[test]
fn origin_master_without_head_is_ok() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "origin-master");
    add_origin(&repo);
    track(&repo, "master", &sha);
    prove(repo.path(), &stock()).unwrap();
}

#[test]
fn origin_head_to_non_main_is_ok() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "origin-trunk");
    add_origin(&repo);
    track(&repo, "trunk", &sha);
    set_origin_head(&repo, "trunk");
    prove(repo.path(), &stock()).unwrap();
}

#[test]
fn base_ref_trunk_without_origin_head_is_ok() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "base-ref-trunk");
    add_origin(&repo);
    track(&repo, "trunk", &sha);
    prove(repo.path(), &super::candidate_names(Some("trunk"))).unwrap();
}

#[test]
fn origin_without_default_tracking_ref_fails() {
    let suite = Suite::new("git-default-history");
    let (repo, _) = fixture(&suite, "no-tracking");
    add_origin(&repo);
    let err = prove(repo.path(), &stock()).unwrap_err();
    assert!(format!("{err:#}").contains("origin exists"), "{err:#}");
}

#[test]
fn origin_trunk_alone_needs_head_or_base_ref() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "trunk-alone");
    add_origin(&repo);
    track(&repo, "trunk", &sha);
    let err = prove(repo.path(), &stock()).unwrap_err();
    assert!(format!("{err:#}").contains("origin exists"), "{err:#}");
    prove(repo.path(), &super::candidate_names(Some("trunk"))).unwrap();
    set_origin_head(&repo, "trunk");
    prove(repo.path(), &stock()).unwrap();
}

#[test]
fn origin_hotfix_alone_is_not_the_default() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "hotfix-alone");
    add_origin(&repo);
    track(&repo, "hotfix", &sha);
    let err = prove(repo.path(), &stock()).unwrap_err();
    assert!(format!("{err:#}").contains("origin exists"), "{err:#}");
}

#[test]
fn unpeelable_origin_head_does_not_fall_through_to_main() {
    let suite = Suite::new("git-default-history");
    let (repo, sha) = fixture(&suite, "unpeelable-head");
    add_origin(&repo);
    track(&repo, "main", &sha);
    set_origin_head(&repo, "trunk");
    let err = prove(repo.path(), &stock()).unwrap_err();
    assert!(format!("{err:#}").contains("origin/trunk"), "{err:#}");
}

#[test]
fn github_https_url_has_no_credentials() {
    let url = super::github_https_url_on("https://github.com", "victor-software-house/qctl");
    insta::assert_snapshot!(url, @"https://github.com/victor-software-house/qctl.git");
}

#[test]
fn github_https_url_honors_custom_server_and_trims_trailing_slash() {
    let url = super::github_https_url_on("https://github.example.com/", "acme/demo");
    assert_eq!(url, "https://github.example.com/acme/demo.git");
    let fallback = super::github_https_url_on("", "acme/demo");
    assert_eq!(fallback, "https://github.com/acme/demo.git");
}

#[test]
fn github_git_user_is_x_access_token() {
    assert_eq!(super::github_git_user(), "x-access-token");
}

#[test]
fn ensure_origin_head_skips_fetch_when_the_ref_exists() {
    let suite = Suite::new("git-fetch");
    let (repo, sha) = fixture(&suite, "skip-fetch");
    repo.git(&["remote", "add", "origin", "https://127.0.0.1:1/nope.git"]);
    track(&repo, "main", &sha);
    super::ensure_origin_head(repo.path(), "main", &super::FetchDefault::Origin).unwrap();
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

    super::ensure_origin_head(work.path(), "main", &super::FetchDefault::Origin).unwrap();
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
    assert!(format!("{error:#}").contains("shallow"), "{error:#}");

    super::ensure_full_history(&work, "main", &super::FetchDefault::Origin).unwrap();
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
    super::ensure_full_history(repo.path(), "main", &super::FetchDefault::Origin).unwrap();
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
    let error = super::files_on_merge_base(work.path(), &manifest, &candidates).unwrap_err();
    assert!(
        format!("{error:#}").contains("fetch the default branch"),
        "{error:#}"
    );

    super::ensure_comparable(work.path(), "main", &super::FetchDefault::Origin).unwrap();
    let files = super::files_on_merge_base(work.path(), &manifest, &candidates).unwrap();
    let base = files[0].as_deref().expect("Cargo.toml at the merge-base");
    assert_eq!(version_line(base).as_deref(), Some("0.0.2"));
}

#[rstest]
#[case(None, Some("trunk"), Some("develop"), &["trunk", "main", "master", "develop"][..])]
#[case(Some("stable"), Some("trunk"), None, &["stable", "trunk", "main", "master"][..])]
#[case(None, Some("main"), Some("main"), &["main", "master"][..])]
#[case(None, None, Some("develop"), &["main", "master", "develop"][..])]
fn release_candidates_put_the_event_default_after_the_configured_branch(
    #[case] configured: Option<&str>,
    #[case] base_ref: Option<&str>,
    #[case] event_default: Option<&str>,
    #[case] expected: &[&str],
) {
    assert_eq!(
        super::release_candidate_names(configured, base_ref, event_default),
        expected
    );
}

#[test]
fn a_full_clone_with_the_branch_is_not_fetched_for_a_comparison() {
    let suite = Suite::new("git-fetch");
    let (repo, sha) = fixture(&suite, "full-with-branch");
    // An origin that does not exist: a fetch would fail.
    repo.git(&["remote", "add", "origin", "file:///nonexistent/verctl"]);
    track(&repo, "main", &sha);
    super::ensure_comparable(repo.path(), "main", &super::FetchDefault::Origin).unwrap();
}

#[test]
fn a_full_clone_without_the_branch_fetches_it_for_a_comparison() {
    let suite = Suite::new("git-fetch");
    let (upstream, tip) = fixture(&suite, "upstream");
    let work = TestRepo::init(suite.scenario("work"));
    work.commit("local");
    let url = format!("file://{}", upstream.path().display());
    work.git(&["remote", "add", "origin", &url]);

    super::ensure_comparable(work.path(), "main", &super::FetchDefault::Origin).unwrap();
    assert_eq!(work.git(&["rev-parse", "refs/remotes/origin/main"]), tip);
}

#[test]
fn fetch_one_branch_does_not_set_depth() {
    let src = include_str!("remote.rs");
    assert!(
        !src.contains("opts.depth"),
        "a depth-limited fetch leaves the tip parentless so graph_descendant_of cannot prove ancestry"
    );
}

#[test]
fn configured_default_branch_is_only_verctl_default_branch() {
    let src = include_str!("remote.rs");
    let start = src
        .find("pub fn configured_default_branch")
        .expect("configured_default_branch");
    let rest = &src[start..];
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

#[test]
fn fetched_default_branch_keeps_parents_for_ancestry() {
    let suite = Suite::new("git-fetch");
    let upstream = TestRepo::init(suite.scenario("upstream"));
    upstream.commit("A");

    let work = TestRepo::init(suite.scenario("work"));
    let url = format!("file://{}", upstream.path().display());
    work.git(&["remote", "add", "origin", &url]);
    super::ensure_origin_head(work.path(), "main", &super::FetchDefault::Origin).unwrap();
    let first = work.git(&["rev-parse", "refs/remotes/origin/main"]);
    work.git(&["update-ref", "--no-deref", "HEAD", &first]);

    upstream.file("b.txt", "b\n");
    upstream.commit("B");
    upstream.file("c.txt", "c\n");
    upstream.commit("C");

    work.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    work.git(&["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"]);
    super::ensure_origin_head(work.path(), "main", &super::FetchDefault::Origin).unwrap();
    prove(work.path(), &stock()).unwrap();
}

#[test]
fn origin_head_wins_over_main_when_they_differ() {
    let suite = Suite::new("git-default-history");
    let (repo, first) = fixture(&suite, "origin-head-wins");
    add_origin(&repo);
    repo.file("extra.txt", "x\n");
    let second = repo.commit("ahead");
    track(&repo, "main", &first);
    track(&repo, "trunk", &second);
    set_origin_head(&repo, "trunk");
    prove(repo.path(), &stock()).unwrap();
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
    let off = super::prove_default_history(repo.path(), &stock())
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

    let error = super::prove_default_history(&work, &stock()).unwrap_err();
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
    assert_eq!(super::workflows_differ(built.path()).unwrap(), None);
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
    let differs = super::workflows_differ(built.path())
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
    assert!(super::workflows_differ(bare.path()).unwrap().is_some());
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
        super::workflows_differ_at(built.path(), Some(tip)).unwrap(),
        None
    );

    let _guard = SnapshotScope::new()
        .literal(release, "<release>")
        .literal(tip, "<tip>")
        .bind_to_scope();

    let at_head = super::workflows_differ_at(built.path(), Some(&"0".repeat(40)))
        .expect("check workflows at unknown sha")
        .expect("expected workflow difference at HEAD");
    insta::assert_snapshot!(
        at_head,
        @".github/workflows/ at HEAD <release> differs from the default branch at <tip>"
    );
    let unset = super::workflows_differ_at(built.path(), None)
        .expect("check workflows without sha")
        .expect("expected workflow difference at HEAD");
    insta::assert_snapshot!(
        unset,
        @".github/workflows/ at HEAD <release> differs from the default branch at <tip>"
    );

    let at_run = super::workflows_differ_at(built.path(), Some(release))
        .expect("check workflows at release sha")
        .expect("expected workflow difference at GITHUB_SHA");
    insta::assert_snapshot!(
        at_run,
        @".github/workflows/ at GITHUB_SHA <release> differs from the default branch at <tip>"
    );
}

#[test]
fn head_behind_origin_main_is_ok() {
    let suite = Suite::new("git-default-history");
    let (repo, first) = fixture(&suite, "head-behind");
    add_origin(&repo);
    repo.file("extra.txt", "x\n");
    let second = repo.commit("ahead");
    track(&repo, "main", &second);
    repo.git(&["update-ref", "--no-deref", "HEAD", &first]);
    prove(repo.path(), &stock()).unwrap();
}

#[test]
fn extract_tag_tree_reads_local_annotated_tag_and_preserves_files() {
    let suite = Suite::new("git-extract");
    let built = GitScenario::new(suite.scenario("annotated"))
        .step("release", "release 0.1.0", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .annotated_tag("v0.1.0", "v0.1.0")
        .step("next", "next", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.1\"\n");
        })
        .build();

    let dest = suite.scenario("dest");
    let extracted = super::extract_tag_tree(
        built.path(),
        "v0.1.0",
        dest.path(),
        &super::FetchDefault::Origin,
    )
    .unwrap();
    assert_eq!(extracted, dest.path());
    assert_eq!(dest.read("Cargo.toml"), "version = \"0.1.0\"\n");
}

#[test]
fn extract_tag_tree_fetches_missing_tag_in_shallow_clone() {
    let suite = Suite::new("git-extract");
    let upstream = GitScenario::new(suite.scenario("upstream"))
        .step("release", "v0.1.0", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .tag("v0.1.0")
        .step("ahead", "ahead", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.1\"\n");
        })
        .build();

    let parent = suite.scenario("clone");
    let url = format!("file://{}", upstream.path().display());
    git(
        parent.path(),
        &["clone", "-q", "--depth", "1", "--no-tags", &url, "work"],
    );
    let work = parent.path().join("work");
    let dest = suite.scenario("dest");
    let extracted =
        super::extract_tag_tree(&work, "v0.1.0", dest.path(), &super::FetchDefault::Origin)
            .unwrap();
    assert_eq!(extracted, dest.path());
    assert_eq!(dest.read("Cargo.toml"), "version = \"0.1.0\"\n");
}

#[test]
fn extract_tag_tree_fails_naming_missing_tag() {
    let suite = Suite::new("git-extract");
    let (repo, _) = fixture(&suite, "missing-tag");
    let dest = suite.scenario("dest");
    let error = super::extract_tag_tree(
        repo.path(),
        "v9.9.9",
        dest.path(),
        &super::FetchDefault::Origin,
    )
    .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("v9.9.9"), "{message}");
}
