use indoc::indoc;
use verctl_git::prepare_branch_changes;
use verctl_github::{BranchCommitRequest, FileAddition};
use verctl_test_support::{GitScenario, Suite};

use super::build_graphql_commit_request;

#[test]
fn build_graphql_commit_request_maps_additions_and_deletions() {
    let suite = Suite::new("release-pr-graphql");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file(
                ".changeset/bump.md",
                indoc! {"
                    ---
                    demo: patch
                    ---

                    Fix.
                "},
            );
        })
        .build();
    let base_sha = built.sha("base").to_owned();

    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    built.root().remove(".changeset/bump.md");

    let prepared = prepare_branch_changes(
        built.path(),
        &[
            built.path().join("Cargo.toml"),
            built.path().join(".changeset/bump.md"),
        ],
    )
    .unwrap()
    .expect("prepared changes");
    assert!(prepared.is_github_graphql_eligible());

    let request = build_graphql_commit_request(
        "verctl/release/main".into(),
        "chore(release): version packages".into(),
        prepared,
    );
    assert_eq!(
        request,
        BranchCommitRequest {
            branch: "verctl/release/main".into(),
            base_sha,
            message: "chore(release): version packages".into(),
            additions: vec![FileAddition {
                path: "Cargo.toml".into(),
                contents: b"version = \"0.1.1\"\n".to_vec(),
            }],
            deletions: vec![".changeset/bump.md".into()],
        }
    );
}
