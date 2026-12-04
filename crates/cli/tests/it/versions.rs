//! The merge-base version guard: a manifest version must match the default
//! branch unless exempt.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "fixture setup unwraps; a broken fixture fails the test"
)]

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

use indoc::{formatdoc, indoc};
use tempfile::TempDir;
use verctl::config::Config;
use verctl::git;
use verctl::versions::{self, Skip};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;

const ORIGIN: &str = "https://github.com/victor-software-house/verctl.git";

fn track_origin_main(dir: &Path, sha: &str) {
    common::git(dir, &["remote", "add", "origin", ORIGIN]);
    common::git(dir, &["update-ref", "refs/remotes/origin/main", sha]);
}

fn write_crate(root: &Path, version: &str) {
    common::write_config(
        root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    fs::write(
        root.join("Cargo.toml"),
        formatdoc! {r#"
            [package]
            name = "demo"
            version = "{version}"
        "#},
    )
    .unwrap();
}

fn repo_with_origin_main(version: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), version);
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    dir
}

/// A Version PR's changes left in the working tree. The merge-base on
/// `origin/main` has demo 1.0.0 and one patch fragment. The tree contains
/// 1.0.1, its CHANGELOG section, and no fragment.
fn version_pr() -> TempDir {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    let fragment = dir.path().join(".changeset/fix.md");
    fs::create_dir_all(fragment.parent().unwrap()).unwrap();
    fs::write(
        &fragment,
        indoc! {"
            ---
            demo: patch
            ---

            Fix.
        "},
    )
    .unwrap();
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    let short = &sha[..7];
    write_crate(dir.path(), "1.0.1");
    fs::write(
        dir.path().join("CHANGELOG.md"),
        formatdoc! {"
            # Changelog

            ## demo 1.0.1

            - Fix ([`{short}`](https://github.com/victor-software-house/verctl/commit/{sha})).
        "},
    )
    .unwrap();
    fs::remove_file(fragment).unwrap();
    dir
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
    let dir = repo_with_origin_main("1.0.0");
    check(dir.path(), Skip::None).unwrap();
}

#[test]
fn hand_edited_version_fails() {
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    let err = check(dir.path(), Skip::None).unwrap_err();
    assert!(
        format!("{err:#}").contains("demo 1.0.0 -> 1.0.1"),
        "{err:#}"
    );
}

/// Deleting a released `VERSION` file is drift and never a new package. The
/// next `version` would read `0.0.0` and write `0.0.1` over `1.2.0`.
#[test]
fn deleting_a_released_version_file_fails() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    common::write_config(
        dir.path(),
        indoc! {"
            packages:
              - name: templates
                path: VERSION
        "},
    );
    fs::write(dir.path().join("VERSION"), "1.2.0\n").unwrap();
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    fs::remove_file(dir.path().join("VERSION")).unwrap();
    let err = check(dir.path(), Skip::None).unwrap_err();
    assert!(
        format!("{err:#}").contains("templates 1.2.0 -> 0.0.0"),
        "{err:#}"
    );
}

/// A declared package whose manifest is gone fails the check and names it,
/// as `version` would, instead of dropping out of the report.
#[test]
fn a_missing_manifest_fails_and_names_the_package() {
    let dir = repo_with_origin_main("1.0.0");
    fs::remove_file(dir.path().join("Cargo.toml")).unwrap();
    let err = check(dir.path(), Skip::None).unwrap_err();
    assert!(format!("{err:#}").contains("package demo"), "{err:#}");
}

#[test]
fn fragment_only_change_still_matches() {
    let dir = repo_with_origin_main("1.0.0");
    fs::create_dir_all(dir.path().join(".changeset")).unwrap();
    fs::write(
        dir.path().join(".changeset/note.md"),
        indoc! {"
            ---
            demo: patch
            ---

            A fragment. Version is still 1.0.0.
        "},
    )
    .unwrap();
    check(dir.path(), Skip::None).unwrap();
}

#[test]
fn version_packages_branch_is_exempt() {
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    check(dir.path(), Skip::VersionBranch).unwrap();
}

#[test]
fn ci_is_exempt() {
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    check(dir.path(), Skip::Ci).unwrap();
}

#[test]
fn new_package_not_on_default_is_ok() {
    let dir = repo_with_origin_main("1.0.0");
    fs::write(
        dir.path().join(common::TEST_CONFIG_FILE),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
              - name: fresh
                path: crates/fresh/Cargo.toml
        "},
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("crates/fresh")).unwrap();
    fs::write(
        dir.path().join("crates/fresh/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "fresh"
            version = "0.0.1"
        "#},
    )
    .unwrap();
    check(dir.path(), Skip::None).unwrap();
}

#[test]
fn no_origin_is_ok() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    check(dir.path(), Skip::None).unwrap();
}

#[test]
fn bun_package_json_hand_edit_fails() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    common::write_config(
        dir.path(),
        indoc! {r#"
            packages:
              - name: "@org/pkg"
                path: package.json
        "#},
    );
    fs::write(
        dir.path().join("package.json"),
        indoc! {r#"
            { "name": "@org/pkg", "version": "0.1.0" }
        "#},
    )
    .unwrap();
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    fs::write(
        dir.path().join("package.json"),
        indoc! {r#"
            { "name": "@org/pkg", "version": "0.2.0" }
        "#},
    )
    .unwrap();
    let err = check(dir.path(), Skip::None).unwrap_err();
    assert!(
        format!("{err:#}").contains("@org/pkg 0.1.0 -> 0.2.0"),
        "{err:#}"
    );
}

#[test]
fn cli_hand_edit_fails_with_one_stderr_report() {
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    let output = check_cmd(dir.path()).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert!(stderr.contains("demo"), "{stderr}");
    assert!(stderr.contains("1.0.0"), "{stderr}");
    assert!(stderr.contains("1.0.1"), "{stderr}");
    assert!(stderr.contains("fragment"), "{stderr}");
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
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    let output = check_cmd(dir.path())
        .env("CI", "true")
        .env("GITHUB_ACTIONS", "true")
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn behind_released_main_without_local_edit_is_ok() {
    let dir = repo_with_origin_main("1.0.0");
    let first = common::git(dir.path(), &["rev-parse", "HEAD"]);
    common::git(dir.path(), &["branch", "feature", &first]);
    write_crate(dir.path(), "1.1.0");
    let released = common::commit_all(dir.path(), "release");
    assert_ne!(released, first);
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", &released],
    );
    common::git(dir.path(), &["checkout", "-q", "-f", "feature"]);
    assert_eq!(common::git(dir.path(), &["rev-parse", "HEAD"]), first);
    check(dir.path(), Skip::None).unwrap();
}

#[test]
fn nested_config_maps_onto_the_git_tree() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    fs::create_dir_all(dir.path().join("crates/demo")).unwrap();
    common::write_config(
        &dir.path().join("crates/demo"),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    fs::write(
        dir.path().join("crates/demo/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    )
    .unwrap();
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    fs::write(
        dir.path().join("crates/demo/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.1"
        "#},
    )
    .unwrap();
    let err = versions::require_with(
        &dir.path().join("crates/demo"),
        &Config::load(
            &dir.path()
                .join("crates/demo")
                .join(common::TEST_CONFIG_FILE),
        )
        .unwrap(),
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
    let dir = repo_with_origin_main("1.0.0");
    common::git(dir.path(), &["checkout", "-q", "-b", "verctl/release/main"]);
    assert_eq!(
        git::current_branch(dir.path()).as_deref(),
        Some("verctl/release/main")
    );
}

#[test]
fn pull_request_head_ref_is_not_an_exemption() {
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    let output = check_cmd(dir.path())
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
fn pull_request_cmd(root: &Path, server: &MockServer) -> Command {
    pull_request_checks_cmd(root, server, &["versions"])
}

/// `check` with `checks` named, as the CI job of pull request 7 runs it.
fn pull_request_checks_cmd(root: &Path, server: &MockServer, checks: &[&str]) -> Command {
    let event = root.join("event.json");
    fs::write(
        &event,
        r#"{"pull_request":{"number":7,"labels":[{"name":"verctl:version"}],"head":{"ref":"verctl/release/main"},"base":{"ref":"main"}}}"#,
    )
    .unwrap();
    let mut cmd = checks_cmd(root, checks);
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
    let dir = version_pr();
    let output = pull_request_cmd(dir.path(), server).output().unwrap();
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
    let server = MockServer::start().await;
    let dir = version_pr();
    let output = pull_request_checks_cmd(dir.path(), &server, &[])
        .args(["--format", "pretty"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("fragments  ok, 0 fragment(s)"), "{stdout}");
    assert!(stdout.contains("   served  ok"), "{stdout}");
    assert!(!stdout.contains("versions"), "{stdout}");
    let requests = server.received_requests().await.expect("recorded");
    assert!(requests.is_empty(), "{requests:?}");
}

/// Named checks run in their own order, each once, and the report lists each
/// one that ran.
#[test]
fn the_report_lists_each_check_that_ran() {
    let dir = repo_with_origin_main("1.0.0");
    let output = checks_cmd(dir.path(), &["versions", "fragments", "versions"])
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
    let dir = repo_with_origin_main("1.0.0");
    let event = dir.path().join("event.json");
    fs::write(&event, r#"{"pull_request":{"number":7}}"#).unwrap();
    let output = check_cmd(dir.path())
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
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    let event = dir.path().join("event.json");
    fs::write(
        &event,
        r#"{"action":"checks_requested","merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-7-0000000000000000000000000000000000000001","base_ref":"refs/heads/main"}}"#,
    )
    .unwrap();
    let output = check_cmd(dir.path())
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
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    let event = dir.path().join("event.json");
    fs::write(
        &event,
        r#"{"issue":{"labels":[{"name":"verctl:version"}]}}"#,
    )
    .unwrap();
    let output = check_cmd(dir.path())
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
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    let output = check_cmd(dir.path())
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
fn repo_with_next() -> TempDir {
    let dir = repo_with_origin_main("1.0.0");
    common::git(dir.path(), &["checkout", "-q", "-b", "next"]);
    fs::write(dir.path().join("next.txt"), "next\n").unwrap();
    let next = common::commit_all(dir.path(), "next work");
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/next", &next],
    );
    common::git(dir.path(), &["checkout", "-q", "main"]);
    write_crate(dir.path(), "1.0.1");
    let main = common::commit_all(dir.path(), "release 1.0.1");
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", &main],
    );
    common::git(dir.path(), &["checkout", "-q", "next"]);
    dir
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
    let dir = repo_with_next();
    common::git(dir.path(), &["merge", "-q", "--no-edit", "main"]);
    let report = check_next(dir.path()).unwrap();
    assert_eq!(report.rows[0].remote.as_deref(), Some("1.0.0"));
    assert_eq!(report.rows[0].released.as_deref(), Some("1.0.1"));
}

/// Typing the version `main` released, without its history, is a hand edit.
#[test]
fn a_hand_edit_on_next_fails() {
    let dir = repo_with_next();
    write_crate(dir.path(), "1.0.1");
    let err = check_next(dir.path()).unwrap_err();
    assert!(
        format!("{err:#}").contains("demo 1.0.0 -> 1.0.1"),
        "{err:#}"
    );
}

/// Actions leaves `origin/HEAD` unset, so a default branch named `trunk`
/// resolves from the pull request's base for both merge-bases.
#[test]
fn a_pull_request_into_trunk_resolves_both_merge_bases() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    let sha = common::commit_all(dir.path(), "init");
    common::git(dir.path(), &["remote", "add", "origin", ORIGIN]);
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/trunk", &sha],
    );
    let output = check_cmd(dir.path())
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
    let dir = version_pr();
    common::git(dir.path(), &["checkout", "-q", "-b", "verctl/release/main"]);
    let output = check_cmd(dir.path()).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("version-pr"), "{stdout}");
}

/// The version branch exempts the version step's changes and nothing else: a
/// version no fragment plans fails the content check there.
#[test]
fn a_hand_edit_on_the_version_branch_fails() {
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    common::git(dir.path(), &["checkout", "-q", "-b", "verctl/release/main"]);
    let output = check_cmd(dir.path()).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("Cargo.toml"), "{stderr}");
    assert!(stderr.contains("does not write"), "{stderr}");
}

/// The Changesets branch name is not a Version PR: a hand edit there
/// fails like anywhere else.
#[test]
fn old_version_packages_branch_is_not_exempt() {
    let dir = repo_with_origin_main("1.0.0");
    write_crate(dir.path(), "1.0.1");
    common::git(dir.path(), &["checkout", "-q", "-b", "version-packages"]);
    let output = check_cmd(dir.path()).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("demo"), "{stderr}");
    assert!(stderr.contains("1.0.1"), "{stderr}");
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

fn write_changelog(root: &Path, body: &str) {
    fs::write(root.join("CHANGELOG.md"), body).unwrap();
}

fn write_fragment(root: &Path, name: &str, packages: &str) {
    let path = root.join(".changeset").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        formatdoc! {"
            ---
            {packages}
            ---

            Change.
        "},
    )
    .unwrap();
}

/// Only the Version PR writes a CHANGELOG section for a version.
#[test]
fn a_pull_request_that_adds_a_changelog_section_fails() {
    let dir = repo_with_origin_main("1.0.0");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Fix.
        "},
    );
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(!passed, "{text}");
    assert!(text.contains("CHANGELOG.md"), "{text}");
    assert!(text.contains("adds the section for 1.0.1"), "{text}");
}

/// A heading whose name is corrected still names the version it named, so
/// the pull request adds no section.
#[test]
fn fixing_a_changelog_heading_typo_passes() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## dmeo 1.0.0
        "},
    );
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## demo 1.0.0
        "},
    );
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(passed, "{text}");
}

/// Merging `main` into `next` brings the section `main` released.
#[test]
fn merging_a_released_changelog_section_into_next_passes() {
    let dir = repo_with_next();
    common::git(dir.path(), &["checkout", "-q", "main"]);
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Fix.
        "},
    );
    let main = common::commit_all(dir.path(), "changelog 1.0.1");
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", &main],
    );
    common::git(dir.path(), &["checkout", "-q", "next"]);
    common::git(dir.path(), &["merge", "-q", "--no-edit", "main"]);
    let mut cmd = check_cmd(dir.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_BASE_REF", "next");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
}

/// A merge queue run skips the pull request rules, as it skips versions.
#[test]
fn a_merge_queue_run_skips_an_added_changelog_section() {
    let dir = repo_with_origin_main("1.0.0");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## 1.0.1
        "},
    );
    let event = dir.path().join("event.json");
    fs::write(
        &event,
        r#"{"action":"checks_requested","merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-7-0000000000000000000000000000000000000001","base_ref":"refs/heads/main"}}"#,
    )
    .unwrap();
    let mut cmd = check_cmd(dir.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_REPOSITORY", "owner/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
    assert!(text.contains("merge-queue"), "{text}");
}

/// A crate at 1.0.0 that opts out of publishing on `origin/main`.
fn unpublished_crate() -> TempDir {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    fs::write(
        dir.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
            publish = false
        "#},
    )
    .unwrap();
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    write_crate(dir.path(), "1.0.0");
    dir
}

/// Publishing a package for the first time needs a release of it.
#[test]
fn starting_to_publish_without_a_fragment_fails() {
    let dir = unpublished_crate();
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(!passed, "{text}");
    assert!(
        text.contains("demo: publishes nothing at the merge-base and publishes now"),
        "{text}"
    );
    assert!(text.contains("add a fragment that bumps demo"), "{text}");
}

#[test]
fn starting_to_publish_with_a_patch_fragment_passes() {
    let dir = unpublished_crate();
    write_fragment(dir.path(), "publish.md", "demo: patch");
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(passed, "{text}");
}

/// A `none` fragment moves no version, so no release follows it.
#[test]
fn starting_to_publish_with_a_none_fragment_fails() {
    let dir = unpublished_crate();
    write_fragment(dir.path(), "publish.md", "demo: none");
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(!passed, "{text}");
    assert!(text.contains("add a fragment that bumps demo"), "{text}");
}

#[test]
fn declaring_publisher_none_without_a_fragment_fails() {
    let dir = repo_with_origin_main("1.0.0");
    common::write_config(
        dir.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    let (passed, text) = run(check_cmd(dir.path()));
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
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    common::write_config(
        dir.path(),
        indoc! {"
            packages:
              - name: tools
                path: Cargo.toml
        "},
    );
    fs::write(
        dir.path().join("Cargo.toml"),
        indoc! {r#"
            [workspace]
            members = ["a", "b"]
            resolver = "3"

            [workspace.package]
            version = "1.0.0"
            edition = "2024"
        "#},
    )
    .unwrap();
    let member = |name: &str, extra: &str| {
        let dir = dir.path().join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version.workspace = true
                edition.workspace = true
                {extra}
            "#},
        )
        .unwrap();
    };
    member("a", "");
    member("b", "publish = false");
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);
    member("b", "");
    let (passed, text) = run(check_cmd(dir.path()));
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
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## 1.0.0
        "},
    );
    common::commit_all(dir.path(), "init");
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(passed, "{text}");
}

/// `next` branched from `main`. Then `main` released demo 1.0.1 and turned
/// publishing on. Now `next` merges `main`. The publish change came with that
/// release, and the Version PR consumed its fragment.
#[test]
fn a_released_publish_change_merged_into_next_passes() {
    let dir = unpublished_crate();
    common::git(dir.path(), &["checkout", "-q", "--", "."]);
    common::git(dir.path(), &["checkout", "-q", "-b", "next"]);
    fs::write(dir.path().join("next.txt"), "next").unwrap();
    let next = common::commit_all(dir.path(), "next work");
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/next", &next],
    );
    common::git(dir.path(), &["checkout", "-q", "main"]);
    write_crate(dir.path(), "1.0.1");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## 1.0.1

            - Publish.
        "},
    );
    let main = common::commit_all(dir.path(), "release 1.0.1");
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", &main],
    );
    common::git(dir.path(), &["checkout", "-q", "next"]);
    common::git(dir.path(), &["merge", "-q", "--no-edit", "main"]);
    let mut cmd = check_cmd(dir.path());
    cmd.env("GITHUB_ACTIONS", "true")
        .env("GITHUB_BASE_REF", "next");
    let (passed, text) = run(cmd);
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG to a new path without adding a new version
/// section passes `check versions`.
#[test]
fn moving_a_changelog_with_no_new_section_passes() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    let changelog = indoc! {"
        # Changelog

        ## demo 1.0.0

        - Initial release.
    "};
    write_changelog(dir.path(), changelog);
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);

    common::write_config(
        dir.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    fs::remove_file(dir.path().join("CHANGELOG.md")).unwrap();
    fs::create_dir_all(dir.path().join("docs")).unwrap();
    fs::write(dir.path().join("docs/CHANGELOG.md"), changelog).unwrap();
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG while adding a new version section still fails
/// and names the added version.
#[test]
fn moving_a_changelog_while_adding_a_new_section_fails() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);

    common::write_config(
        dir.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    fs::remove_file(dir.path().join("CHANGELOG.md")).unwrap();
    fs::create_dir_all(dir.path().join("docs")).unwrap();
    fs::write(
        dir.path().join("docs/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 1.0.1

            - Sneaky addition.

            ## demo 1.0.0

            - Initial release.
        "},
    )
    .unwrap();
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(!passed, "{text}");
    assert!(text.contains("1.0.1"), "{text}");
}

/// Renaming a package and moving its CHANGELOG together keeps every historical
/// section whose body matches the removed CHANGELOG, while still rejecting any
/// newly added section.
#[test]
fn renaming_a_package_and_moving_its_changelog_keeps_unchanged_sections() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - Initial release.
        "},
    );
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);

    common::write_config(
        dir.path(),
        indoc! {"
            packages:
              - name: tool
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    fs::remove_file(dir.path().join("CHANGELOG.md")).unwrap();
    fs::create_dir_all(dir.path().join("docs")).unwrap();
    fs::write(
        dir.path().join("docs/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## tool 1.0.0

            - Initial release.
        "},
    )
    .unwrap();
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(passed, "{text}");
}

/// Moving a package's CHANGELOG while editing wording inside an existing
/// section passes through the merge-base config's previous `changelog_path`.
#[test]
fn moving_a_changelog_while_editing_historical_text_passes_via_config_history() {
    let dir = TempDir::new().unwrap();
    common::init(dir.path());
    write_crate(dir.path(), "1.0.0");
    write_changelog(
        dir.path(),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First release typo.
        "},
    );
    let sha = common::commit_all(dir.path(), "init");
    track_origin_main(dir.path(), &sha);

    common::write_config(
        dir.path(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                changelog: docs/CHANGELOG.md
        "},
    );
    fs::remove_file(dir.path().join("CHANGELOG.md")).unwrap();
    fs::create_dir_all(dir.path().join("docs")).unwrap();
    fs::write(
        dir.path().join("docs/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 1.0.0

            - First release fixed wording.
        "},
    )
    .unwrap();
    let (passed, text) = run(check_cmd(dir.path()));
    assert!(passed, "{text}");
}
