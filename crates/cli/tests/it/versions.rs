//! The merge-base version guard: a manifest version must match the default
//! branch unless exempt.

use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use indoc::{formatdoc, indoc};
use verctl::config::Config;
use verctl::git;
use verctl::versions::{self, Skip};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{self, Root, Suite, TestRepo};

const ORIGIN: &str = "https://github.com/victor-software-house/verctl.git";

fn track_origin_main(repo: &TestRepo<'_>, sha: &str) {
    repo.git(&["remote", "add", "origin", ORIGIN]);
    repo.git(&["update-ref", "refs/remotes/origin/main", sha]);
}

fn write_crate(root: &Root<'_>, version: &str) {
    let _ = common::write_config(
        root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        formatdoc! {r#"
            [package]
            name = "demo"
            version = "{version}"
        "#},
    );
}

fn repo_with_origin_main<'suite>(
    suite: &'suite Suite,
    name: &str,
    version: &str,
) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    write_crate(repo.root(), version);
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    repo
}

/// A Version PR's changes left in the working tree. The merge-base on
/// `origin/main` has demo 1.0.0 and one patch fragment. The tree contains
/// 1.0.1, its CHANGELOG section, and no fragment.
fn version_pr<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    write_crate(repo.root(), "1.0.0");
    repo.file(
        ".changeset/fix.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix.
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    let short = &sha[..7];
    write_crate(repo.root(), "1.0.1");
    repo.file(
        "CHANGELOG.md",
        formatdoc! {"
            # Changelog

            ## demo [1.0.1](https://github.com/victor-software-house/verctl/compare/v1.0.0...v1.0.1) - 2026-12-05

            - Fix ([`{short}`](https://github.com/victor-software-house/verctl/commit/{sha})).
        "},
    );
    repo.root().remove(".changeset/fix.md");
    repo
}

fn load(root: &Path) -> Config {
    Config::load(&root.join(common::TEST_CONFIG_FILE)).unwrap()
}

/// The check of a pull request into `main`: its base is the default branch.
fn check(root: &Path, skip: Skip) -> anyhow::Result<versions::Report> {
    let stock = versions::stock_candidates();
    versions::require_with(root, &load(root), skip, &stock, &stock)
}

/// Isolate from the host Actions event. Version PR CI sets
/// `GITHUB_EVENT_PATH` and a token; leaking them into these processes would
/// exempt a hand-edit. Callers that need a var set it
/// after this helper.
fn is_host_actions_key(key: &str) -> bool {
    key == "CI" || key.starts_with("GITHUB_")
}

/// Everything the child may keep: no host Actions key, and nothing stripped
/// from every verctl child by [`common::is_cleared`]. Otherwise `env_clear`
/// followed by `envs` would put those back.
///
/// Split from the environment it reads so the rule is testable against a
/// planted one. `std::env` cannot be given a non-Unicode key without
/// `set_var`, and `unsafe_code = "forbid"` rules that out. `vars()` would
/// panic on such a key, so this never decodes one. A key we cannot read is not
/// a key we are stripping.
fn inherited(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> impl Iterator<Item = (OsString, OsString)> {
    vars.into_iter().filter(|(key, _)| {
        !key.to_str().is_some_and(is_host_actions_key) && !common::is_cleared(key)
    })
}

/// `check` with `checks` named, in `root`, with no host Actions key.
fn checks_cmd(root: &Path, checks: &[&str]) -> Command {
    let mut cmd = common::verctl();
    cmd.env_clear()
        .envs(inherited(env::vars_os()))
        .current_dir(root)
        .arg("check")
        .args(checks)
        .args(["--color", "never"]);
    cmd
}

fn check_cmd(root: &Path) -> Command {
    checks_cmd(root, &["versions"])
}

#[test]
fn matching_version_is_ok() {
    let suite = Suite::new("versions-matching");
    let repo = repo_with_origin_main(&suite, "match", "1.0.0");
    check(repo.path(), Skip::None).unwrap();
}

#[test]
fn hand_edited_version_fails() {
    let suite = Suite::new("versions-hand-edit");
    let repo = repo_with_origin_main(&suite, "edit", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let err = check(repo.path(), Skip::None).unwrap_err();
    assert!(
        format!("{err:#}").contains("demo 1.0.0 -> 1.0.1"),
        "{err:#}"
    );
}

/// Deleting a released `VERSION` file is drift and never a new package. The
/// next `version` would read `0.0.0` and write `0.0.1` over `1.2.0`.
#[test]
fn deleting_a_released_version_file_fails() {
    let suite = Suite::new("versions-deleted-file");
    let repo = TestRepo::init(suite.scenario("deleted"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: templates
                path: VERSION
        "},
    );
    repo.file("VERSION", "1.2.0\n");
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    repo.root().remove("VERSION");
    let err = check(repo.path(), Skip::None).unwrap_err();
    assert!(
        format!("{err:#}").contains("templates 1.2.0 -> 0.0.0"),
        "{err:#}"
    );
}

/// A declared package whose manifest is gone fails the check and names it,
/// as `version` would, instead of dropping out of the report.
#[test]
fn a_missing_manifest_fails_and_names_the_package() {
    let suite = Suite::new("versions-missing-manifest");
    let repo = repo_with_origin_main(&suite, "missing", "1.0.0");
    repo.root().remove("Cargo.toml");
    let err = check(repo.path(), Skip::None).unwrap_err();
    assert!(format!("{err:#}").contains("package demo"), "{err:#}");
}

#[test]
fn fragment_only_change_still_matches() {
    let suite = Suite::new("versions-fragment-only");
    let repo = repo_with_origin_main(&suite, "frag", "1.0.0");
    repo.file(
        ".changeset/note.md",
        indoc! {"
            ---
            demo: patch
            ---

            A fragment. Version is still 1.0.0.
        "},
    );
    check(repo.path(), Skip::None).unwrap();
}

#[test]
fn version_packages_branch_is_exempt() {
    let suite = Suite::new("versions-branch-exempt");
    let repo = repo_with_origin_main(&suite, "branch", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    check(repo.path(), Skip::VersionBranch).unwrap();
}

#[test]
fn ci_is_exempt() {
    let suite = Suite::new("versions-ci-exempt");
    let repo = repo_with_origin_main(&suite, "ci", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    check(repo.path(), Skip::Ci).unwrap();
}

#[test]
fn new_package_not_on_default_is_ok() {
    let suite = Suite::new("versions-new-package");
    let repo = repo_with_origin_main(&suite, "new", "1.0.0");
    repo.file(
        common::TEST_CONFIG_FILE,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
              - name: fresh
                path: crates/fresh/Cargo.toml
        "},
    )
    .file(
        "crates/fresh/Cargo.toml",
        indoc! {r#"
            [package]
            name = "fresh"
            version = "0.0.1"
        "#},
    );
    check(repo.path(), Skip::None).unwrap();
}

#[test]
fn no_origin_is_ok() {
    let suite = Suite::new("versions-no-origin");
    let repo = TestRepo::init(suite.scenario("local"));
    write_crate(repo.root(), "1.0.0");
    check(repo.path(), Skip::None).unwrap();
}

#[test]
fn bun_package_json_hand_edit_fails() {
    let suite = Suite::new("versions-bun-edit");
    let repo = TestRepo::init(suite.scenario("bun"));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: "@org/pkg"
                path: package.json
        "#},
    );
    repo.file(
        "package.json",
        indoc! {r#"
            { "name": "@org/pkg", "version": "0.1.0" }
        "#},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    repo.file(
        "package.json",
        indoc! {r#"
            { "name": "@org/pkg", "version": "0.2.0" }
        "#},
    );
    let err = check(repo.path(), Skip::None).unwrap_err();
    assert!(
        format!("{err:#}").contains("@org/pkg 0.1.0 -> 0.2.0"),
        "{err:#}"
    );
}

#[test]
fn cli_hand_edit_fails_with_one_stderr_report() {
    let suite = Suite::new("versions-cli-hand-edit");
    let repo = repo_with_origin_main(&suite, "cli", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let output = check_cmd(repo.path()).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    insta::assert_snapshot!(stderr, @"
    versions	differ

    name	default	local
    demo	1.0.0	1.0.1

    error	manifest versions differ from the merge-base of the default branch (demo 1.0.0 -> 1.0.1); write a .changeset fragment instead of editing versions
    ");
}

/// Asserting against the real environment would prove nothing on a host with
/// no `GITHUB_*` set. Plant one instead, including a key that is not valid
/// UTF-8, so both halves of the rule apply everywhere. That `check_cmd` applies
/// the rule is what the CLI tests above already prove: remove its `env_clear`
/// and four of them fail wherever host keys exist.
#[cfg(unix)]
#[test]
fn actions_keys_are_dropped_and_unreadable_keys_survive() {
    use std::os::unix::ffi::OsStringExt;

    let opaque = OsString::from_vec(vec![0xff, 0xfe]);
    let planted = vec![
        (OsString::from("PATH"), OsString::from("/usr/bin")),
        (OsString::from("CI"), OsString::from("true")),
        (
            OsString::from("GITHUB_EVENT_PATH"),
            OsString::from("/event.json"),
        ),
        (OsString::from("GITHUB_BASE_REF"), OsString::from("main")),
        (
            OsString::from("VERCTL_CONFIG"),
            OsString::from("elsewhere.yaml"),
        ),
        (OsString::from("FORCE_COLOR"), OsString::from("3")),
        (opaque.clone(), OsString::from("not utf-8")),
    ];
    let kept: Vec<OsString> = inherited(planted).map(|(key, _)| key).collect();
    assert_eq!(kept, [OsString::from("PATH"), opaque]);
}

#[test]
fn host_actions_keys_are_not_inherited() {
    assert!(is_host_actions_key("CI"));
    assert!(is_host_actions_key("GITHUB_EVENT_PATH"));
    assert!(is_host_actions_key("GITHUB_BASE_REF"));
    assert!(is_host_actions_key("GITHUB_REPOSITORY"));
    assert!(is_host_actions_key("GITHUB_HEAD_REF"));
    assert!(is_host_actions_key("GITHUB_REF_NAME"));
    assert!(!is_host_actions_key("PATH"));
    assert!(!is_host_actions_key("HOME"));
}

#[test]
fn ci_env_does_not_skip() {
    let suite = Suite::new("versions-ci-no-skip");
    let repo = repo_with_origin_main(&suite, "ci", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let output = check_cmd(repo.path())
        .env("CI", "true")
        .env("GITHUB_ACTIONS", "true")
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn behind_released_main_without_local_edit_is_ok() {
    let suite = Suite::new("versions-behind-main");
    let repo = repo_with_origin_main(&suite, "behind", "1.0.0");
    let first = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["branch", "feature", &first]);
    write_crate(repo.root(), "1.1.0");
    let released = repo.commit("release");
    assert_ne!(released, first);
    repo.git(&["update-ref", "refs/remotes/origin/main", &released]);
    repo.git(&["checkout", "-q", "-f", "feature"]);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), first);
    check(repo.path(), Skip::None).unwrap();
}

#[test]
fn nested_config_maps_onto_the_git_tree() {
    let suite = Suite::new("versions-nested-config");
    let repo = TestRepo::init(suite.scenario("nested"));
    repo.file(
        format!("crates/demo/{}", common::TEST_CONFIG_FILE),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    )
    .file(
        "crates/demo/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    repo.file(
        "crates/demo/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.1"
        "#},
    );
    let nested = repo.path().join("crates/demo");
    let err = versions::require_with(
        &nested,
        &Config::load(&nested.join(common::TEST_CONFIG_FILE)).unwrap(),
        Skip::None,
        &versions::stock_candidates(),
        &versions::stock_candidates(),
    )
    .unwrap_err();
    assert!(
        format!("{err:#}").contains("demo 1.0.0 -> 1.0.1"),
        "{err:#}"
    );
}

#[test]
fn current_branch_reads_the_version_branch() {
    let suite = Suite::new("versions-current-branch");
    let repo = repo_with_origin_main(&suite, "branch", "1.0.0");
    repo.git(&["checkout", "-q", "-b", "verctl/release/main"]);
    assert_eq!(
        git::current_branch(repo.path()).as_deref(),
        Some("verctl/release/main")
    );
}

#[test]
fn pull_request_head_ref_is_not_an_exemption() {
    let suite = Suite::new("versions-pr-head-ref");
    let repo = repo_with_origin_main(&suite, "head", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_HEAD_REF", "verctl/release/main")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A GitHub API that answers pull request 7 with its head repository, head
/// branch, and base.
async fn pull_api(head_repo: &str, head_ref: &str, base_ref: &str) -> MockServer {
    let server = MockServer::start().await;
    let body = serde_json::json!({
        "id": 1,
        "number": 7,
        "url": "https://api.github.com/repos/owner/demo/pulls/7",
        "locked": false,
        "labels": [{"id": 1, "node_id": "L", "url": "https://api.github.com/l", "name": "verctl:version", "color": "ffffff", "default": false}],
        "head": {
            "ref": head_ref,
            "sha": "0000000000000000000000000000000000000001",
            "repo": {"id": 2, "name": "demo", "full_name": head_repo, "url": format!("https://api.github.com/repos/{head_repo}")}
        },
        "base": {"ref": base_ref, "sha": "0000000000000000000000000000000000000002"}
    });
    Mock::given(method("GET"))
        .and(path("/repos/owner/demo/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    server
}

/// `check versions` as the CI job of pull request 7 runs it, with the pull
/// request read from `server`. The payload claims a Version PR, which the
/// check must not trust.
fn pull_request_cmd(root: &Root<'_>, server: &MockServer) -> Command {
    pull_request_checks_cmd(root, server, &["versions"])
}

/// `check` with `checks` named, as the CI job of pull request 7 runs it.
fn pull_request_checks_cmd(root: &Root<'_>, server: &MockServer, checks: &[&str]) -> Command {
    let event = root.file(
        "event.json",
        r#"{"pull_request":{"number":7,"labels":[{"name":"verctl:version"}],"head":{"ref":"verctl/release/main"},"base":{"ref":"main"}}}"#,
    );
    let mut cmd = checks_cmd(root.path(), checks);
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", server.uri())
        .env("GITHUB_TOKEN", "token");
    cmd
}

/// Whether `check versions` passes for pull request 7 as `server` describes
/// it, with the changes of a Version PR.
fn pull_request_passes(server: &MockServer) -> bool {
    let suite = Suite::new("versions-pr-passes");
    let repo = version_pr(&suite, "pr");
    let output = pull_request_cmd(repo.root(), server).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.success(),
        stdout.contains("version-pr"),
        "{stdout}{stderr}"
    );
    output.status.success()
}

/// Bare `check` runs `fragments` and `served`, which need only the checkout.
/// The CI job of a Version PR, whose `check versions` reads the pull request
/// from the API, passes it with no request sent.
#[tokio::test]
async fn bare_check_sends_no_request() {
    let suite = Suite::new("versions-bare-check");
    let server = MockServer::start().await;
    let repo = version_pr(&suite, "bare");
    let output = pull_request_checks_cmd(repo.root(), &server, &[])
        .args(["--format", "pretty"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        stdout,
        indoc! {"
            fragments  ok, 0 fragment(s)
               served  ok
        "}
    );
    let requests = server.received_requests().await.expect("recorded");
    assert!(requests.is_empty(), "{requests:?}");
}

/// Named checks run in their own order, each once, and the report lists each
/// one that ran.
#[test]
fn the_report_lists_each_check_that_ran() {
    let suite = Suite::new("versions-report-checks");
    let repo = repo_with_origin_main(&suite, "report", "1.0.0");
    let output = checks_cmd(repo.path(), &["versions", "fragments", "versions"])
        .args(["--format", "pretty"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        stdout,
        indoc! {"
            fragments  ok, 0 fragment(s)
             versions  match
        "}
    );
}

/// An ordinary pull request that changes no version reads no API, so it
/// passes without a token.
#[test]
fn a_pull_request_that_changes_no_version_reads_no_api() {
    let suite = Suite::new("versions-pr-no-change");
    let repo = repo_with_origin_main(&suite, "pr", "1.0.0");
    let event = repo
        .root()
        .file("event.json", r#"{"pull_request":{"number":7}}"#);
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!stdout.contains("version-pr"), "{stdout}");
}

/// A merge queue run skips a changed version without reading the API. The
/// Version PR's own entry carries its versions, and so does every entry behind
/// it.
#[test]
fn a_merge_queue_run_skips_a_changed_version() {
    let suite = Suite::new("versions-merge-queue");
    let repo = repo_with_origin_main(&suite, "mq", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let event = repo.root().file(
        "event.json",
        r#"{"action":"checks_requested","merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-7-0000000000000000000000000000000000000001","base_ref":"refs/heads/main"}}"#,
    );
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("merge-queue"), "{stdout}");
}

#[tokio::test]
async fn the_version_pr_identity_is_exempt() {
    let server = pull_api("owner/demo", "verctl/release/main", "main").await;
    assert!(pull_request_passes(&server));
}

#[tokio::test]
async fn a_version_branch_from_a_fork_is_not_an_exemption() {
    let server = pull_api("fork/demo", "verctl/release/main", "main").await;
    assert!(!pull_request_passes(&server));
}

/// A base changed after opening does not match the head branch, whatever the
/// event payload contained.
#[tokio::test]
async fn a_retargeted_version_pr_is_not_an_exemption() {
    let server = pull_api("owner/demo", "verctl/release/main", "next").await;
    assert!(!pull_request_passes(&server));
}

/// Labels are never read: the Version PR label on an ordinary branch exempts
/// nothing.
#[tokio::test]
async fn a_labeled_ordinary_pull_request_is_not_an_exemption() {
    let server = pull_api("owner/demo", "feat/bump", "main").await;
    assert!(!pull_request_passes(&server));
}

#[test]
fn issue_event_label_is_not_an_exemption() {
    let suite = Suite::new("versions-issue-label");
    let repo = repo_with_origin_main(&suite, "issue", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let event = repo.root().file(
        "event.json",
        r#"{"issue":{"labels":[{"name":"verctl:version"}]}}"#,
    );
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn github_ref_name_is_not_an_exemption() {
    let suite = Suite::new("versions-ref-name");
    let repo = repo_with_origin_main(&suite, "ref", "1.0.0");
    write_crate(repo.root(), "1.0.1");
    let output = check_cmd(repo.path())
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_REF_NAME", "verctl/release/main")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repository whose `main` released 1.0.1 after `next` branched from it at
/// 1.0.0, with both branches tracked on `origin` and HEAD on `next`.
fn repo_with_next<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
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
fn check_next(root: &Path) -> anyhow::Result<versions::Report> {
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

/// Run `check versions` and return whether it passed, with its output.
fn run(mut cmd: Command) -> (bool, String) {
    let output = cmd.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

fn write_changelog(root: &Root<'_>, body: &str) {
    root.file("CHANGELOG.md", body);
}

fn write_fragment(root: &Root<'_>, name: &str, packages: &str) {
    root.file(
        format!(".changeset/{name}"),
        formatdoc! {"
            ---
            {packages}
            ---

            Change.
        "},
    );
}

/// Only the Version PR writes a CHANGELOG section for a version.
#[test]
fn a_pull_request_that_adds_a_changelog_section_fails() {
    let suite = Suite::new("versions-changelog-add");
    let repo = repo_with_origin_main(&suite, "add", "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Fix.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    insta::assert_snapshot!(text, @"
    ver: this pull request makes 1 change(s) only the Version PR may make:
    CHANGELOG.md: adds the section for 1.0.1, which only the Version PR writes
    ");
}

/// Hand-added dated and compare-linked CHANGELOG headings fail on
/// non-Version PRs like plain headings.
#[test]
fn a_pull_request_that_adds_dated_and_linked_changelog_sections_fails() {
    let suite = Suite::new("versions-changelog-add-dated-linked");
    let repo = repo_with_origin_main(&suite, "dated-linked", "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo [1.0.2](https://github.com/org/repo/compare/v1.0.1...v1.0.2) - 2026-12-06

            - Compare-linked fix.

            ## 1.0.1 - 2026-12-05

            - Dated fix.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    insta::assert_snapshot!(text, @"
    ver: this pull request makes 2 change(s) only the Version PR may make:
    CHANGELOG.md: adds the section for 1.0.1, which only the Version PR writes
    CHANGELOG.md: adds the section for 1.0.2, which only the Version PR writes
    ");
}

/// A heading whose name is corrected still names the version it named, so
/// the pull request adds no section.
#[test]
fn fixing_a_changelog_heading_typo_passes() {
    let suite = Suite::new("versions-changelog-typo");
    let repo = TestRepo::init(suite.scenario("typo"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## dmeo 1.0.0
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// Merging `main` into `next` brings the section `main` released.
#[test]
fn merging_a_released_changelog_section_into_next_passes() {
    let suite = Suite::new("versions-merge-changelog-next");
    let repo = repo_with_next(&suite, "merge");
    repo.git(&["checkout", "-q", "main"]);
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Fix.
        "},
    );
    let main = repo.commit("changelog 1.0.1");
    repo.git(&["update-ref", "refs/remotes/origin/main", &main]);
    repo.git(&["checkout", "-q", "next"]);
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    let mut cmd = check_cmd(repo.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_BASE_REF", "next");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
}

/// A merge queue run skips the pull request rules, as it skips versions.
#[test]
fn a_merge_queue_run_skips_an_added_changelog_section() {
    let suite = Suite::new("versions-mq-changelog");
    let repo = repo_with_origin_main(&suite, "mq", "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1
        "},
    );
    let event = repo.root().file(
        "event.json",
        r#"{"action":"checks_requested","merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-7-0000000000000000000000000000000000000001","base_ref":"refs/heads/main"}}"#,
    );
    let mut cmd = check_cmd(repo.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
    assert!(text.contains("merge-queue"), "{text}");
}

/// A crate at 1.0.0 that opts out of publishing on `origin/main`.
fn unpublished_crate<'suite>(suite: &'suite Suite, name: &str) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    write_crate(repo.root(), "1.0.0");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
            publish = false
        "#},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    write_crate(repo.root(), "1.0.0");
    repo
}

/// Publishing a package for the first time needs a release of it.
#[test]
fn starting_to_publish_without_a_fragment_fails() {
    let suite = Suite::new("versions-start-publish");
    let repo = unpublished_crate(&suite, "start");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    insta::assert_snapshot!(text, @"
    ver: this pull request makes 1 change(s) only the Version PR may make:
    demo: publishes nothing at the merge-base and publishes now, and no added
    fragment bumps it; add a fragment that bumps demo, so the next Version PR
    releases it under the new setting
    ");
}

#[test]
fn starting_to_publish_with_a_patch_fragment_passes() {
    let suite = Suite::new("versions-start-publish-patch");
    let repo = unpublished_crate(&suite, "start");
    write_fragment(repo.root(), "publish.md", "demo: patch");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// A `none` fragment moves no version, so no release follows it.
#[test]
fn starting_to_publish_with_a_none_fragment_fails() {
    let suite = Suite::new("versions-start-publish-none");
    let repo = unpublished_crate(&suite, "start");
    write_fragment(repo.root(), "publish.md", "demo: none");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(text.contains("add a fragment that bumps demo"), "{text}");
}

#[test]
fn declaring_publisher_none_without_a_fragment_fails() {
    let suite = Suite::new("versions-publisher-none");
    let repo = repo_with_origin_main(&suite, "none", "1.0.0");
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(
        text.contains("demo: publishes at the merge-base and publishes nothing now"),
        "{text}"
    );
}

/// A workspace package publishes its members, so a member that starts to
/// publish changes what the package releases.
#[test]
fn a_workspace_member_that_starts_to_publish_needs_a_fragment() {
    let suite = Suite::new("versions-ws-member-publish");
    let repo = TestRepo::init(suite.scenario("ws"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: tools
                path: Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["a", "b"]
            resolver = "3"

            [workspace.package]
            version = "1.0.0"
            edition = "2024"
        "#},
    );
    let member = |name: &str, extra: &str| {
        repo.file(format!("{name}/src/lib.rs"), "").file(
            format!("{name}/Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version.workspace = true
                edition.workspace = true
                {extra}
            "#},
        );
    };
    member("a", "");
    member("b", "publish = false");
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);
    member("b", "");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(
        text.contains("tools: publishes a at the merge-base and publishes a, b now"),
        "{text}"
    );
}

/// With no merge-base to compare with, a CHANGELOG's released sections are
/// not additions.
#[test]
fn a_changelog_with_no_origin_passes() {
    let suite = Suite::new("versions-changelog-no-origin");
    let repo = TestRepo::init(suite.scenario("local"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.0
        "},
    );
    repo.commit("init");
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// `next` branched from `main`. Then `main` released demo 1.0.1 and turned
/// publishing on. Now `next` merges `main`. The publish change came with that
/// release, and the Version PR consumed its fragment.
#[test]
fn a_released_publish_change_merged_into_next_passes() {
    let suite = Suite::new("versions-merge-publish-next");
    let repo = unpublished_crate(&suite, "merge");
    repo.git(&["checkout", "-q", "--", "."]);
    repo.git(&["checkout", "-q", "-b", "next"]);
    repo.file("next.txt", "next");
    let next = repo.commit("next work");
    repo.git(&["update-ref", "refs/remotes/origin/next", &next]);
    repo.git(&["checkout", "-q", "main"]);
    write_crate(repo.root(), "1.0.1");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Publish.
        "},
    );
    let main = repo.commit("release 1.0.1");
    repo.git(&["update-ref", "refs/remotes/origin/main", &main]);
    repo.git(&["checkout", "-q", "next"]);
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    let mut cmd = check_cmd(repo.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_BASE_REF", "next");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG to a new path without adding a new version
/// section passes `check versions`.
#[test]
fn moving_a_changelog_with_no_new_section_passes() {
    let suite = Suite::new("versions-move-changelog");
    let repo = TestRepo::init(suite.scenario("move"));
    write_crate(repo.root(), "1.0.0");
    let changelog = indoc! {"
        # Changelog

        ## demo 1.0.0

        - Initial release.
    "};
    write_changelog(repo.root(), changelog);
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file("docs/CHANGELOG.md", changelog);
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG while adding a new version section still fails
/// and names the added version.
#[test]
fn moving_a_changelog_while_adding_a_new_section_fails() {
    let suite = Suite::new("versions-move-changelog-add");
    let repo = TestRepo::init(suite.scenario("move"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file(
        "docs/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.0.1

            - Sneaky addition.

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(!passed, "{text}");
    assert!(text.contains("1.0.1"), "{text}");
}

/// Renaming a package and moving its CHANGELOG together keeps every historical
/// section whose body matches the removed CHANGELOG, while still rejecting any
/// newly added section.
#[test]
fn renaming_a_package_and_moving_its_changelog_keeps_unchanged_sections() {
    let suite = Suite::new("versions-rename-move-changelog");
    let repo = TestRepo::init(suite.scenario("rename"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: tool
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file(
        "docs/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## tool 1.0.0

            - Initial release.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG while editing wording inside an existing
/// section passes through the merge-base config's previous `changelog_path`.
#[test]
fn moving_a_changelog_while_editing_historical_text_passes_via_config_history() {
    let suite = Suite::new("versions-move-changelog-edit");
    let repo = TestRepo::init(suite.scenario("move"));
    write_crate(repo.root(), "1.0.0");
    write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First release typo.
        "},
    );
    let sha = repo.commit("init");
    track_origin_main(&repo, &sha);

    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    repo.root().remove("CHANGELOG.md");
    repo.file(
        "docs/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First release fixed wording.
        "},
    );
    let (passed, text) = run(check_cmd(repo.path()));
    assert!(passed, "{text}");
}
