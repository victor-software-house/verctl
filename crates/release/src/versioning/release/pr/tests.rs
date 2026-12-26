use std::path::PathBuf;

use indoc::indoc;
use rstest::rstest;
use verctl_core::driver::{Driver, Text};
use verctl_core::env::version_branch;
use verctl_core::fragment::Bump;
use verctl_git::prepare_branch_changes;
use verctl_github::{BranchCommitRequest, FileAddition};
use verctl_test_support::{GitScenario, Suite};

use super::{build_graphql_commit_request, is_prerelease_only};
use crate::prepare::PlanEntry;

fn entry(name: &str, from: &str, to: &str) -> PlanEntry {
    PlanEntry {
        name: name.to_owned(),
        from: from.to_owned(),
        to: to.to_owned(),
        bump: Bump::Patch,
        path: PathBuf::from("VERSION"),
        driver: Driver::Text {
            text: Text::Version,
            after: None,
        },
    }
}

#[rstest]
#[case::empty(vec![], false)]
#[case::single_rc(vec![entry("a", "0.1.0", "0.2.0-rc.1")], true)]
#[case::multiple_rc(vec![entry("a", "0.1.0", "0.2.0-rc.1"), entry("b", "1.0.0-alpha.1", "1.0.0-alpha.2")], true)]
#[case::stable(vec![entry("a", "0.1.0", "0.1.1")], false)]
#[case::promotion(vec![entry("a", "0.2.0-rc.1", "0.2.0")], false)]
#[case::mixed(vec![entry("a", "0.1.0", "0.2.0-rc.1"), entry("b", "1.0.0", "1.0.1")], false)]
fn is_prerelease_only_checks_every_target(#[case] plan: Vec<PlanEntry>, #[case] expected: bool) {
    assert_eq!(is_prerelease_only(&plan), expected);
}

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

    let branch = version_branch("main");
    let request = build_graphql_commit_request(
        branch.clone(),
        "chore(release): version packages".into(),
        prepared,
    );
    assert_eq!(
        request,
        BranchCommitRequest {
            branch,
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
