mod branches;
mod changelogs;
mod exemptions;

use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use indoc::{formatdoc, indoc};
use verctl::config::Config;
use verctl::versions::Skip;
use verctl::{git, versions};

use crate::common;
use crate::common::{Root, Suite, TestRepo, cargo_manifest as manifest};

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

pub(super) fn repo_with_origin_main<'suite>(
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

pub(super) fn check_cmd(root: &Path) -> Command {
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

/// Run `check versions` and return whether it passed, with its output.
pub(super) fn run(mut cmd: Command) -> (bool, String) {
    let output = cmd.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

pub(super) fn write_changelog(root: &Root<'_>, body: &str) {
    root.file("CHANGELOG.md", body);
}
