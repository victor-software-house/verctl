use indoc::formatdoc;
use verctl_test_support::{BuiltRepo, GitScenario, Suite, TestRepo, git};

use super::super::{VersionCommit, tagged_commit};
use super::{fixture, version_file, version_line, write_version};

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
    let extracted = crate::extract_tag_tree(
        built.path(),
        "v0.1.0",
        dest.path(),
        &crate::FetchDefault::Origin,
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
        crate::extract_tag_tree(&work, "v0.1.0", dest.path(), &crate::FetchDefault::Origin)
            .unwrap();
    assert_eq!(extracted, dest.path());
    assert_eq!(dest.read("Cargo.toml"), "version = \"0.1.0\"\n");
}

#[test]
fn extract_tag_tree_fails_naming_missing_tag() {
    let suite = Suite::new("git-extract");
    let (repo, _) = fixture(&suite, "missing-tag");
    let dest = suite.scenario("dest");
    let error = crate::extract_tag_tree(
        repo.path(),
        "v9.9.9",
        dest.path(),
        &crate::FetchDefault::Origin,
    )
    .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("v9.9.9"), "{message}");
}
