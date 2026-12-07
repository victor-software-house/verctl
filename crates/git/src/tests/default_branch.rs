use rstest::rstest;
use verctl_test_support::{SnapshotScope, Suite, TestRepo};

use super::fetch::prove;
use super::{add_origin, fixture};

pub(super) fn stock() -> Vec<String> {
    crate::candidate_names(None)
}

pub(super) fn track(repo: &TestRepo<'_>, name: &str, sha: &str) {
    repo.git(&["update-ref", &format!("refs/remotes/origin/{name}"), sha]);
}

fn set_origin_head(repo: &TestRepo<'_>, name: &str) {
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        &format!("refs/remotes/origin/{name}"),
    ]);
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
    assert_eq!(crate::candidate_names(base_ref), expected);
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
    assert_eq!(crate::head_sha(repo.path()).unwrap(), sha);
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
    prove(repo.path(), &crate::candidate_names(Some("trunk"))).unwrap();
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
    prove(repo.path(), &crate::candidate_names(Some("trunk"))).unwrap();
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
    let url = crate::github_https_url_on("https://github.com", "victor-software-house/qctl");
    insta::assert_snapshot!(url, @"https://github.com/victor-software-house/qctl.git");
}

#[test]
fn github_https_url_honors_custom_server_and_trims_trailing_slash() {
    let url = crate::github_https_url_on("https://github.example.com/", "acme/demo");
    assert_eq!(url, "https://github.example.com/acme/demo.git");
    let fallback = crate::github_https_url_on("", "acme/demo");
    assert_eq!(fallback, "https://github.com/acme/demo.git");
}

#[test]
fn github_git_user_is_x_access_token() {
    assert_eq!(crate::github_git_user(), "x-access-token");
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
        crate::release_candidate_names(configured, base_ref, event_default),
        expected
    );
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
