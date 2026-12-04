use indoc::indoc;
use verctl_core::config::Changelog;
use verctl_git::pull_request_number;
use verctl_github as github;

use super::*;

fn in_repo_author(login: &str, kind: &str) -> github::PullAuthor {
    github::PullAuthor {
        login: login.into(),
        kind: kind.into(),
        from_fork: false,
    }
}

fn fork_author(login: &str, kind: &str) -> github::PullAuthor {
    github::PullAuthor {
        login: login.into(),
        kind: kind.into(),
        from_fork: true,
    }
}

fn maintainers() -> Changelog {
    let mut changelog = Changelog::default();
    changelog.internal_authors = vec!["any-victor".into()];
    changelog
}

#[test]
fn a_listed_maintainer_on_an_in_repo_branch_is_not_credited() {
    assert!(!credits(
        &maintainers(),
        &in_repo_author("any-victor", "User")
    ));
}

#[test]
fn a_listed_maintainer_from_a_fork_is_not_credited() {
    assert!(!credits(&maintainers(), &fork_author("any-victor", "User")));
    assert!(!credits(&maintainers(), &fork_author("Any-Victor", "User")));
}

#[test]
fn an_outside_contributor_from_a_fork_is_credited() {
    assert!(credits(&maintainers(), &fork_author("octo", "User")));
}

#[test]
fn a_bot_is_not_credited() {
    assert!(!credits(
        &maintainers(),
        &fork_author("renovate[bot]", "Bot")
    ));
}

#[test]
fn a_squash_subject_names_its_pull_request() {
    assert_eq!(pull_request_number("fix: the parser (#12)"), Some(12));
    assert_eq!(pull_request_number("fix: the parser (#12)  "), Some(12));
    assert_eq!(pull_request_number("fix: the parser"), None);
    assert_eq!(pull_request_number("fix: (#12) in the middle"), None);
    assert_eq!(pull_request_number("fix: the parser (#)"), None);
    assert_eq!(pull_request_number("fix: the parser (#+12)"), None);
}

/// A release that bumps one of two packages still has to render a served
/// file that mentions both.
/// The version map therefore covers every package, with the release's
/// version for what it bumps and the manifest's version for the rest.
#[test]
fn a_partial_release_still_knows_every_version() {
    let root = tempfile::TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("core")).unwrap();
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "verctl"
            version = "0.0.3"
        "#},
    )
    .unwrap();
    fs::write(
        root.path().join("core/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "ctl-core"
            version = "0.1.7"
        "#},
    )
    .unwrap();
    let config = Config::parse(indoc! {"
        packages:
          - name: verctl
            path: Cargo.toml
          - name: ctl-core
            path: core/Cargo.toml
    "})
    .unwrap();
    let planned = [("verctl".to_owned(), "0.0.4".to_owned())];
    assert_eq!(
        served_versions(root.path(), &config, &planned),
        [
            ("verctl".to_owned(), "0.0.4".to_owned()),
            ("ctl-core".to_owned(), "0.1.7".to_owned()),
        ]
    );
    fs::remove_file(root.path().join("core/Cargo.toml")).unwrap();
    assert_eq!(
        served_versions(root.path(), &config, &planned),
        [("verctl".to_owned(), "0.0.4".to_owned())],
        "a manifest nothing in this release can read is left out, not fatal"
    );
}
