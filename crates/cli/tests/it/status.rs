//! The `status`, `check`, and `version` commands as run through the binary,
//! including JSON output.

use std::fs;
use std::path::Path;
use std::process::Output;

use common::demo_root;
use indoc::{formatdoc, indoc};
use rstest::rstest;
use tokio::runtime::Builder;
use verctl::docs;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::mocks::github_not_found;
use crate::common::{self, SnapshotScope, Suite, TestRepo, cargo_manifest as manifest};

#[test]
fn status_lists_mixed_packages() {
    let suite = Suite::new("status-mixed-packages");
    let root = suite.scenario("mixed");
    common::write_demo_package(&root);
    root.file(
        ".changeset/restore.md",
        indoc! {r#"
            ---
            forkctl: patch
            "@scope/pkg": minor
            ---

            Restore.
        "#},
    );
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .current_dir(root.path())
        .env("COLUMNS", "120")
        .args(["status", "--format", "pretty", "--color", "never", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        indoc! {"
            ┌────────────┬────────────┬───────┐
            │ file       ┆ package    ┆ bump  │
            ╞════════════╪════════════╪═══════╡
            │ restore.md ┆ @scope/pkg ┆ minor │
            │ restore.md ┆ forkctl    ┆ patch │
            └────────────┴────────────┴───────┘

                pending  1
                    max  minor
                 assets  none
             unreleased  not checked (no GITHUB_TOKEN or GH_TOKEN)
            enforcement  unknown (no GITHUB_TOKEN or GH_TOKEN)
        "}
    );
}

#[test]
fn status_json_uses_the_same_report_without_ansi() {
    let suite = Suite::new("status-json-no-ansi");
    let root = suite.scenario("json");
    common::write_demo_package(&root);
    let _ = common::write_fragment(&root, "change.md", "demo", "patch", "Patch.");
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--format", "json", "--color", "always", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(output.status.success());
    assert_eq!(output.stderr, Vec::<u8>::new());
    assert!(!output.stdout.contains(&0x1b));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(value["pending"], 1);
    assert_eq!(value["max"], "patch");
    assert_eq!(value["fragments"][0]["packages"][0]["name"], "demo");
    assert!(value["unreleased"].is_null(), "{value}");
    assert_eq!(value["unreleased_unchecked"], "no GITHUB_TOKEN or GH_TOKEN");
}

/// `--input` fills `status` from a document as the flags the document names
/// do: the same bytes, whose shape the recorded file pins. `App` adds the flag
/// to every command, so verctl declares none of its own.
#[test]
fn an_input_document_fills_status_as_its_flags_do() {
    let suite = Suite::new("status-input-document");
    let root = suite.scenario("input");
    common::write_demo_package(&root);
    root.file(
        "other/.changeset/change.md",
        common::fragment("demo", "patch", "Patch."),
    );
    root.file("doc.json", r#"{"dir": "other/.changeset"}"#);
    let status = |args: &[&str]| {
        let output = common::verctl()
            .current_dir(root.path())
            .arg("status")
            .args(args)
            .output()
            .expect("spawn");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let from_flags = status(&["--dir", "other/.changeset", "--format", "json"]);
    let from_document = status(&["--input", "doc.json", "--format", "json"]);
    assert_eq!(from_document, from_flags);
    assert_eq!(
        String::from_utf8(from_document).expect("utf-8"),
        verctl_test_support::fixture!("input/status.json").text()
    );
}

/// A key the command does not declare refuses the document, naming its file,
/// line, and key, and exits 2 before `status` reads anything.
#[test]
fn an_unknown_key_in_an_input_document_names_its_file_and_line() {
    let suite = Suite::new("status-unknown-input-key");
    let root = suite.scenario("unknown");
    common::write_demo_package(&root);
    root.file("doc.yaml", "dirr: other\n");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--input", "doc.yaml"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: doc.yaml:1:1: dirr: unknown key `dirr`; `status` takes no argument of that
    name
    ");
}

/// A token is set but the check cannot run, here because the clone has no
/// GitHub `origin`. `status` still reports, with the failure as the reason;
/// only the plan for `--github-output` fails on it.
#[test]
fn a_check_that_fails_leaves_unreleased_unchecked() {
    let suite = Suite::new("status-unreleased-unchecked");
    let repo = TestRepo::init(suite.scenario("unchecked"));
    common::write_demo_package(repo.root());
    let _ = repo.commit("demo 1.0.0");
    let status = |extra: &[&str]| {
        common::verctl()
            .current_dir(repo.path())
            .env_remove("GITHUB_REPOSITORY")
            .env("GITHUB_TOKEN", "test")
            .env("GITHUB_API_URL", "http://127.0.0.1:9")
            .args(["status", "--format", "json"])
            .args(extra)
            .output()
            .expect("spawn")
    };
    let output = status(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(value["unreleased"].is_null(), "{value}");
    assert!(
        value["unreleased_unchecked"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "{value}"
    );
    let out = repo.path().join("out");
    let planned = status(&["--github-output", out.to_str().expect("utf-8")]);
    assert!(!planned.status.success(), "{planned:?}");
}

/// The case `actions/checkout` produces: a depth-1 clone whose version
/// commit lies past the shallow boundary, with a token set. The plan names
/// HEAD and walks no history, so the boundary stops nothing: `status` reaches
/// the tag lookup, and here only the unreachable GitHub leaves the releases
/// unchecked.
#[test]
fn a_depth_1_clone_plans_without_a_history_walk() {
    let suite = Suite::new("status-depth-1-clone");
    let source = TestRepo::init(suite.scenario("source"));
    common::write_demo_package(source.root());
    let _ = source.commit("demo 1.0.0");
    source.file("README.md", "Demo.\n");
    let _ = source.commit("docs: add a readme");
    let work = suite.scenario("work");
    let url = format!("file://{}", source.path().display());
    common::git(
        work.path(),
        &["clone", "-q", "--depth", "1", url.as_str(), "clone"],
    );
    let clone = work.path().join("clone");
    common::git(
        &clone,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    let status = |extra: &[&str]| {
        common::verctl()
            .current_dir(&clone)
            .env("GITHUB_TOKEN", "test")
            .env("GITHUB_API_URL", "http://127.0.0.1:9")
            .arg("status")
            .args(extra)
            .output()
            .expect("spawn")
    };
    let output = status(&["--format", "json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(value["unreleased"].is_null(), "{value}");
    let reason = value["unreleased_unchecked"]
        .as_str()
        .expect("unreleased_unchecked reason");
    assert!(reason.starts_with("read tag v1.0.0:"), "{value}");
}

/// `verctl status --format json` with a token and a repository at
/// `demo@1.0.0` whose `origin` is GitHub. GitHub answers the lookup of tag
/// `v1.0.0` with `answer`.
async fn status_with_tag_lookup(answer: ResponseTemplate) -> Output {
    let suite = Suite::new("status-tag-lookup");
    let repo = TestRepo::init(suite.scenario("repo"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    let _ = repo.commit("demo 1.0.0");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v1.0.0"))
        .respond_with(answer)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", server.uri())
        .args(["status", "--format", "json"])
        .output()
        .expect("spawn")
}

/// A tag ref GitHub would return for `v1.0.0` naming `object`.
fn tag_ref(kind: &str, sha: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "ref": "refs/tags/v1.0.0",
        "node_id": "R",
        "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v1.0.0",
        "object": {
            "type": kind,
            "sha": sha,
            "url": format!("https://api.github.com/repos/acme/demo/git/{kind}s/{sha}")
        }
    }))
}

/// A release tag that GitHub reports on a commit HEAD does not contain at that
/// version is a wrong answer. It is not a lookup that could not run, so
/// `status` fails on it even without `--github-output`.
#[tokio::test]
async fn a_misplaced_release_tag_fails_status() {
    let output = status_with_tag_lookup(tag_ref(
        "commit",
        "1111111111111111111111111111111111111111",
    ))
    .await;
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("tag v1.0.0 names"), "{stderr}");
}

/// A release tag on a tree is a wrong answer too.
#[tokio::test]
async fn a_release_tag_on_a_tree_fails_status() {
    let output =
        status_with_tag_lookup(tag_ref("tree", "2222222222222222222222222222222222222222")).await;
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("tag v1.0.0 names Tree"), "{stderr}");
}

/// A 401 is GitHub's answer to a bad token, and a 403 without a spent rate
/// limit is a refusal. The operator has to fix either, so `status` fails on
/// them rather than reporting the check as not run.
#[tokio::test]
async fn a_rejected_token_fails_status() {
    for status in [401, 403] {
        let output = status_with_tag_lookup(ResponseTemplate::new(status).set_body_json(
            serde_json::json!({
                "message": "Bad credentials",
                "documentation_url": "https://docs.github.com/rest"
            }),
        ))
        .await;
        assert!(!output.status.success(), "{status}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("read tag v1.0.0"), "{status}: {stderr}");
    }
}

/// A 5xx, even an HTML page from a proxy, is no answer. A spent rate limit is
/// none either: a 429, or a 403 with `x-ratelimit-remaining: 0`. In both
/// cases `status` reports the check as not run.
#[tokio::test]
async fn a_github_that_cannot_answer_now_leaves_unreleased_unchecked() {
    for answer in [
        ResponseTemplate::new(502)
            .set_body_raw("<html><body>Bad gateway</body></html>", "text/html"),
        ResponseTemplate::new(429),
        ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0"),
    ] {
        let output = status_with_tag_lookup(answer).await;
        assert!(output.status.success(), "{output:?}");
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
        assert!(value["unreleased"].is_null(), "{value}");
        let reason = value["unreleased_unchecked"].as_str().expect("reason");
        assert!(reason.starts_with("read tag v1.0.0"), "{reason}");
    }
}

#[test]
fn quiet_suppresses_only_successful_pretty_status() {
    let suite = Suite::new("status-quiet-suppresses");
    let root = suite.scenario("quiet");
    common::write_demo_package(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--quiet", "-d"])
        .arg(root.path().join("missing"))
        .output()
        .expect("spawn");
    assert!(output.status.success());
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());
}

#[test]
fn json_errors_use_stderr_and_one_envelope() {
    let suite = Suite::new("status-json-errors");
    let root = suite.scenario("bad");
    root.file(".changeset/bad.md", "nope");
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .args(["check", "--format", "json", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(!output.status.success());
    assert_eq!(output.stdout, Vec::<u8>::new());
    let value: serde_json::Value = serde_json::from_slice(&output.stderr).expect("JSON");
    assert_eq!(value["status"], "err");
    assert_eq!(value["error"]["bin"], "ver");
}

/// Agent shells force colour through `CLICOLOR_FORCE`, `FORCE_COLOR`, and
/// `COLORTERM`. JSON output, a JSON error, and a parse error under
/// `--format json` stay plain whatever those variables set, so `jq` never
/// sees an escape byte.
#[test]
fn json_output_holds_no_escape_byte_under_forced_colour() {
    let suite = Suite::new("status-json-forced-colour");
    let root = suite.scenario("colour");
    common::write_demo_package(&root);
    let good = root.dir("good");
    let bad = root.dir("bad");
    root.file("bad/bad.md", "nope");
    let good = good.to_str().expect("UTF-8 path");
    let bad = bad.to_str().expect("UTF-8 path");
    let cases: [&[&str]; 5] = [
        &["status", "--format", "json", "-d", good],
        &["check", "--format", "json", "-d", bad],
        &["bump", "--bogus", "--format", "json"],
        &["--format", "json", "check", "nosuchcheck"],
        &["--format=json", "nosuchverb"],
    ];
    for args in cases {
        let output = common::verctl()
            .current_dir(root.path())
            .args(args)
            .env("CLICOLOR_FORCE", "1")
            .env("FORCE_COLOR", "3")
            .env("COLORTERM", "truecolor")
            .env_remove("NO_COLOR")
            .output()
            .expect("spawn");
        assert!(
            !output.stdout.contains(&0x1b) && !output.stderr.contains(&0x1b),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let json = if output.status.success() { &output.stdout } else { &output.stderr };
        serde_json::from_slice::<serde_json::Value>(json)
            .unwrap_or_else(|error| panic!("{args:?}: not JSON: {error}"));
    }
}

#[test]
fn instructions_preserve_the_installed_markdown() {
    let output = common::verctl()
        .arg("instructions")
        .output()
        .expect("spawn");
    assert!(output.status.success());
    assert_eq!(output.stderr, Vec::<u8>::new());
    let expected = docs::render_instructions().expect("render instructions");
    assert_eq!(String::from_utf8(output.stdout).expect("utf-8"), expected);
}

#[test]
fn skill_prints_the_installed_agent_skill() {
    let output = common::verctl().arg("skill").output().expect("spawn");
    assert!(output.status.success());
    assert_eq!(output.stderr, Vec::<u8>::new());
    let expected = docs::render_skill().expect("render skill");
    assert_eq!(String::from_utf8(output.stdout).expect("utf-8"), expected);
}

#[test]
fn check_fails_closed_on_bad_fragment() {
    let suite = Suite::new("status-check-bad-fragment");
    let root = suite.scenario("bad");
    root.file(
        ".changeset/bad.md",
        indoc! {"
            nope
        "},
    );
    let dir = root.path().join(".changeset");
    let output = common::verctl()
        .current_dir(common::repo_root())
        .args(["check", "-d"])
        .arg(&dir)
        .output()
        .expect("spawn");
    assert!(!output.status.success());
    let _guard = SnapshotScope::new().path(&dir, "<dir>").bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: <dir>/bad.md
    changeset must start with ---
    ");
}

#[test]
fn prepare_cli_writes_cargo() {
    let suite = Suite::new("status-version-writes-cargo");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cargo = root.read("Cargo.toml");
    assert!(cargo.contains(r#"version = "1.0.1""#), "{cargo}");
}

#[test]
fn prepare_dry_run_writes_nothing() {
    let suite = Suite::new("status-version-dry-run");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .env("COLUMNS", "120")
        .args(["bump", "-n", "--format", "pretty", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        indoc! {"
            ┌──────┬───────┬───────┬───────┐
            │ name ┆ from  ┆ to    ┆ bump  │
            ╞══════╪═══════╪═══════╪═══════╡
            │ demo ┆ 1.0.0 ┆ 1.0.1 ┆ patch │
            └──────┴───────┴───────┴───────┘

            ## demo 1.0.1 - 2026-12-05

            - Patch.

            dry-run  nothing written
        "}
    );
    let cargo = root.read("Cargo.toml");
    assert!(cargo.contains(r#"version = "1.0.0""#), "{cargo}");
    assert!(root.path().join(".changeset/bump.md").exists());
    assert!(!root.path().join("CHANGELOG.md").exists());
}

#[test]
fn prepare_pr_preview_needs_no_auth_and_writes_nothing() {
    let suite = Suite::new("status-version-pr-preview");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_REF_NAME")
        .env_remove("GITHUB_BASE_REF")
        .args(["bump", "--pr", "--preview", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .description("`bump --pr --preview` output outside GitHub Actions")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(
        "status_version_pr_preview",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        root.read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#}
    );
    assert!(root.path().join(".changeset/bump.md").exists());
}

#[test]
fn prepare_no_pr_still_writes() {
    let suite = Suite::new("status-version-no-pr");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--no-pr"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cargo = root.read("Cargo.toml");
    assert!(cargo.contains(r#"version = "1.0.1""#), "{cargo}");
}

#[test]
fn prepare_pr_noops_without_fragments() {
    let suite = Suite::new("status-version-pr-noops");
    let root = suite.scenario("noops");
    common::write_demo_package(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args(["bump", "--pr", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stdout), @"no-op	no version-changing fragments");
}

#[test]
fn prepare_pr_fails_closed_without_github_auth() {
    let suite = Suite::new("status-version-pr-no-auth");
    let root = demo_root(&suite);
    let output = common::verctl()
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .current_dir(root.path())
        .args(["bump", "--pr"])
        .output()
        .expect("spawn");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("GITHUB_TOKEN"), "{stderr}");
}

#[rstest]
#[case::short("short", &["-h"])]
#[case::long("long", &["--help"])]
#[case::bump_short("bump_short", &["bump", "-h"])]
fn help_has_short_and_long(#[case] name: &str, #[case] args: &[&str]) {
    let output = common::verctl().args(args).output().expect("spawn");
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .suffix(name)
        .description(format!("`ver {}` help output", args.join(" ")))
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("help", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn check_ok_when_dir_missing() {
    let suite = Suite::new("status-check-missing-dir");
    let root = suite.scenario("missing");
    let output = common::verctl()
        .current_dir(common::repo_root())
        .args(["check", "--format", "pretty", "--color", "never", "-d"])
        .arg(root.path().join("missing"))
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("fragments  ok, 0 fragment(s)"), "{stdout}");
}

/// verctl never arms a Version PR's merge: a person merges it, so the
/// removed `--auto-merge` is an unknown argument, refused before any write.
#[test]
fn prepare_refuses_auto_merge() {
    let suite = Suite::new("status-version-refuses-auto-merge");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--pr", "--auto-merge", "--color", "never"])
        .output()
        .expect("spawn");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: unexpected argument '--auto-merge' found

    Usage: ver bump --pr

    For more information, try '--help'.
    ");
    assert_eq!(
        root.read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#}
    );
    assert!(root.path().join(".changeset/bump.md").exists());
}

#[test]
fn check_refuses_what_prepare_refuses() {
    let suite = Suite::new("status-check-refuses-first-minor");
    let root = suite.scenario("refuses");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
        "#},
    );
    let check = || {
        common::verctl()
            .current_dir(root.path())
            .args(["check", "--color", "never"])
            .output()
            .expect("spawn")
    };
    let _ = common::write_fragment(&root, "first.md", "demo", "minor", "First.");
    let refused = check();
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("first_minor"), "{stderr}");
    let _ = common::write_fragment(&root, "first.md", "demo", "patch", "First.");
    let passed = check();
    assert!(
        passed.status.success(),
        "{}",
        String::from_utf8_lossy(&passed.stderr)
    );
}

/// Every long option reads `VERCTL_<LONG>`: the environment alone selects
/// JSON, and a flag on the command line wins over its variable.
#[test]
fn verctl_format_selects_json_and_the_flag_wins() {
    let suite = Suite::new("status-verctl-format-env");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status"])
        .env("VERCTL_FORMAT", "json")
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice::<serde_json::Value>(&output.stdout)
        .unwrap_or_else(|error| panic!("stdout is not JSON: {error}"));
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--format", "pretty"])
        .env("VERCTL_FORMAT", "json")
        .output()
        .expect("spawn");
    assert!(output.status.success());
    let parse_err = serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap_err();
    assert!(
        parse_err.is_syntax(),
        "pretty stdout must not parse as JSON: {parse_err}"
    );
}

/// A composite action sets `VERCTL_CONFIG` to `""` for an input it was not
/// given; verctl reads that as unset and discovers `.config/ver.<ext>`.
#[test]
fn an_empty_verctl_config_means_the_default() {
    let suite = Suite::new("status-empty-verctl-config");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--dry-run", "--format", "json"])
        .env("VERCTL_CONFIG", "")
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn cli_discovers_all_supported_config_formats_without_config_flag() {
    let suite = Suite::new("status-config-formats");
    let fixtures = [
        (
            "toml",
            indoc! {r#"
                [[packages]]
                name = "demo"
                path = "Cargo.toml"
            "#},
        ),
        (
            "yaml",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
            "},
        ),
        (
            "yml",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
            "},
        ),
        (
            "jsonc",
            indoc! {r#"
                {
                  // JSONC comment
                  "packages": [{ "name": "demo", "path": "Cargo.toml" }],
                }
            "#},
        ),
        (
            "json",
            indoc! {r#"
                {
                  "packages": [{ "name": "demo", "path": "Cargo.toml" }]
                }
            "#},
        ),
    ];
    for (ext, body) in fixtures {
        let root = suite.scenario(ext);
        root.file(format!(".config/ver.{ext}"), body);
        root.file(
            "Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo"
                version = "1.0.0"
            "#},
        );
        let output = common::verctl()
            .current_dir(root.path())
            .args(["status", "--format", "json"])
            .output()
            .expect("spawn");
        assert!(
            output.status.success(),
            "{ext}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let dup = suite.scenario("dup");
    dup.file(".config/ver.toml", "");
    dup.file(".config/ver.yaml", "");
    let output = common::verctl()
        .current_dir(dup.path())
        .args(["status"])
        .output()
        .expect("spawn");
    assert!(!output.status.success(), "duplicate stems must fail");
    let _guard = SnapshotScope::new()
        .path(dup.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: .config/ver: multiple config files found: .config/ver.toml,
    .config/ver.yaml; keep only one
    ");
}

/// `check` plans without writing, so a package whose `VERSION` file does not
/// exist yet passes and the file stays missing until `version` writes it.
#[test]
fn check_leaves_a_missing_version_file_missing() {
    let suite = Suite::new("status-check-missing-version");
    let root = suite.scenario("missing");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: setup
                path: actions/setup/VERSION
        "},
    );
    let _ = root.dir("actions/setup");
    let _ = common::write_fragment(&root, "first.md", "setup", "patch", "First.");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["check", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!root.path().join("actions/setup/VERSION").exists());
}

/// The verbs 0.8.0 renamed are unknown commands: each exits 2 before it
/// reads any config, with clap's unrecognized subcommand error.
#[test]
fn a_renamed_verb_is_an_unknown_command() {
    let suite = Suite::new("status-renamed-verb");
    let root = suite.scenario("renamed");
    for verb in ["prepare", "pin", "publish", "assets"] {
        let output = common::verctl()
            .current_dir(root.path())
            .args([verb, "--dry-run", "--color", "never"])
            .output()
            .expect("spawn");
        assert_eq!(output.status.code(), Some(2), "{verb}");
        assert_eq!(output.stdout, Vec::<u8>::new(), "{verb}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("unrecognized subcommand '{verb}'")),
            "{stderr}"
        );
    }
}

/// `docs` is an unknown command: verctl waits for no docs.rs build, so the
/// verb is gone with no hidden one left behind.
#[test]
fn docs_is_an_unknown_command() {
    let suite = Suite::new("status-docs-unknown");
    let root = suite.scenario("docs");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["docs", "--color", "never"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unrecognized subcommand 'docs'"),
        "{stderr}"
    );
}

/// `release --plan` is an unknown flag, and under `--format json` the
/// failure is the JSON error on stderr.
#[test]
fn release_plan_is_an_unknown_flag_in_json() {
    let suite = Suite::new("status-release-plan-unknown");
    let root = suite.scenario("plan");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["--format", "json", "release", "--plan"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    let value: serde_json::Value = serde_json::from_slice(&output.stderr).expect("JSON");
    assert_eq!(value["status"], "err");
    let message = value["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("unexpected argument '--plan'"),
        "{message}"
    );
}

/// `check --versions` is an unknown flag: `check versions` replaced it.
#[test]
fn check_versions_flag_is_an_unknown_argument() {
    let suite = Suite::new("status-check-versions-unknown");
    let root = suite.scenario("versions");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["check", "--versions", "--color", "never"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unexpected argument '--versions'"),
        "{stderr}"
    );
}

/// An unknown check exits 2 and lists the known ones.
#[test]
fn an_unknown_check_exits_2_listing_the_checks() {
    let suite = Suite::new("status-unknown-check");
    let root = suite.scenario("check");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["check", "release", "--color", "never"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[possible values: fragments, served, versions, registry, trust]"),
        "{stderr}"
    );
}

#[test]
fn help_leaves_out_the_removed_verbs() {
    let plain = common::verctl().args(["--help"]).output().expect("spawn");
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let no_color = common::verctl()
        .args(["--help", "--color", "never"])
        .output()
        .expect("spawn");
    assert!(
        no_color.status.success(),
        "{}",
        String::from_utf8_lossy(&no_color.stderr)
    );
    assert!(!no_color.stdout.contains(&0x1b), "unexpected ANSI escape");
    assert_eq!(no_color.stdout, plain.stdout);
    let text = String::from_utf8_lossy(&no_color.stdout);
    let listed_commands: Vec<&str> = text
        .lines()
        .skip_while(|line| *line != "Commands")
        .skip(2)
        .take_while(|line| {
            !line.starts_with('╰') && !line.starts_with('└') && !line.trim().is_empty()
        })
        .filter(|line| line.starts_with('│'))
        .filter_map(|line| line.split('┆').next())
        .map(|cell| cell.trim_start_matches('│').trim())
        .filter(|name| !name.is_empty())
        .collect();
    assert!(
        !listed_commands.is_empty(),
        "Commands table missing: {text}"
    );
    for removed in ["prepare", "pin", "publish", "assets"] {
        assert!(
            !listed_commands.contains(&removed),
            "removed verb `{removed}` listed in Commands: {listed_commands:?}"
        );
    }
}

/// The version report lists follow-up commands under `after`; 0.7 called
/// the field `next`.
#[test]
fn version_json_lists_follow_up_commands_under_after() {
    let suite = Suite::new("status-version-after");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--dry-run", "--format", "json"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(value["after"].is_array(), "{value}");
    assert!(value.get("next").is_none(), "{value}");
}

/// A config that only vendors declares no packages, which is valid. `status`
/// plans no package assets for it, and with a token and `--github-output`
/// writes only the release outputs, which list nothing.
#[test]
fn a_config_with_no_packages_has_no_package_assets_to_plan() {
    let suite = Suite::new("status-vendored-no-packages");
    let repo = TestRepo::init(suite.scenario("vendor"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            runners:
              linux:
                labels: [ubuntu-26.04]
            vendored:
              libexample:
                version: 1.4.0
                dir: out/{id}
                files: [LICENSE]
                targets:
                  linux-x64:
                    runner: linux
        "},
    );
    let _ = repo.commit("chore: vendor");
    let output = common::verctl()
        .current_dir(repo.path())
        .args(["status", "--format", "json"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(value["assets"].is_null(), "{value}");

    let out = repo.path().join("github-output");
    let planned = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .args(["status", "--github-output", out.to_str().expect("utf-8")])
        .output()
        .expect("spawn");
    assert!(planned.status.success(), "{planned:?}");
    assert_eq!(
        repo.root().read("github-output"),
        formatdoc! {r#"
            commits=[]
            pending=false
            assets={{"include":[]}}
            declared=
            commit=
            verctl-version={version}
            crates-io=false
        "#, version = env!("CARGO_PKG_VERSION")}
    );
}

/// A GitHub that contains no tag and no Release, so every version a plan has is
/// unpublished. Each tag in `never_asked` fails the test when the plan looks it
/// up.
async fn github_without_releases(never_asked: &[&str]) -> MockServer {
    let server = MockServer::start().await;
    for tag in never_asked {
        Mock::given(method("GET"))
            .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
            .respond_with(github_not_found())
            .expect(0)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/acme/demo/git/ref/tags/.+$"))
        .respond_with(github_not_found())
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/acme/demo/releases/tags/.+$"))
        .respond_with(github_not_found())
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    server
}

/// Put `origin` on GitHub, with `origin/main` at HEAD.
fn on_github(root: &Path) {
    common::git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    let head = common::git(root, &["rev-parse", "HEAD"]);
    common::git(root, &["update-ref", "refs/remotes/origin/main", &head]);
}

/// Run `status --github-output` and return what it wrote and its JSON report.
fn plan_at_head(root: &Path, server: &MockServer) -> (String, serde_json::Value) {
    let out = root.join("github-output");
    let output = common::verctl()
        .current_dir(root)
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", server.uri())
        .args([
            "status",
            "--github-output",
            out.to_str().expect("utf-8"),
            "--format",
            "json",
        ])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        fs::read_to_string(&out).expect("output"),
        serde_json::from_slice(&output.stdout).expect("JSON"),
    )
}

fn row(name: &str, version: &str, commit: &str) -> serde_json::Value {
    serde_json::json!({ "name": name, "version": version, "commit": commit })
}

/// Two packages whose versions different commits set, neither published, are
/// one plan at HEAD: the commit `A` set `core` and the commit `C` set `app`
/// both release from `C`.
#[tokio::test]
async fn packages_bumped_at_different_commits_are_planned_at_head() {
    let suite = Suite::new("status-packages-different-commits");
    let repo = TestRepo::init(suite.scenario("multi"));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: core
                path: core/Cargo.toml
                publisher: none
              - name: app
                path: app/Cargo.toml
                publisher: none
            tags:
              template: "{name}@{version}"
        "#},
    );
    for (package, version) in [("core", "0.3.0"), ("app", "0.2.0")] {
        repo.file(format!("{package}/Cargo.toml"), manifest(package, version));
    }
    let _ = repo.commit("chore: start");
    repo.file("core/Cargo.toml", manifest("core", "0.3.1"));
    let _ = repo.commit("chore(release): core 0.3.1");
    repo.file("app/Cargo.toml", manifest("app", "0.2.1"));
    let head = repo.commit("chore(release): app 0.2.1");
    on_github(repo.path());
    let server = github_without_releases(&[]).await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` when two packages were bumped on different commits")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_different_commits_planned_at_head", written);
    assert_eq!(
        report["unreleased"],
        serde_json::json!([row("core", "0.3.1", &head), row("app", "0.2.1", &head)])
    );
}

/// A version HEAD does not contain stays unreleased.
/// The commit `A` set `core` to 0.3.1, and the commit `C` set it to 0.4.0.
/// The plan has 0.4.0 only, and GitHub is never asked about 0.3.1.
#[tokio::test]
async fn a_version_head_no_longer_holds_is_not_planned() {
    let suite = Suite::new("status-older-version-not-planned");
    let repo = TestRepo::init(suite.scenario("older"));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: core
                path: Cargo.toml
                publisher: none
            tags:
              template: "{name}@{version}"
        "#},
    );
    repo.file("Cargo.toml", manifest("core", "0.3.0"));
    let _ = repo.commit("chore: start");
    repo.file("Cargo.toml", manifest("core", "0.3.1"));
    let _ = repo.commit("chore(release): core 0.3.1");
    repo.file("Cargo.toml", manifest("core", "0.4.0"));
    let head = repo.commit("chore(release): core 0.4.0");
    on_github(repo.path());
    let server = github_without_releases(&["core@0.3.1"]).await;
    let (written, report) = plan_at_head(repo.path(), &server);
    assert!(
        written.contains(&format!(r#"commits=["{head}"]"#)),
        "{written}"
    );
    assert_eq!(
        report["unreleased"],
        serde_json::json!([row("core", "0.4.0", &head)])
    );
}

/// HEAD one commit past the commit that set the version, with the version
/// unpublished: the plan has the version at HEAD.
#[tokio::test]
async fn head_past_the_version_commit_plans_the_version_at_head() {
    let suite = Suite::new("status-head-past-version");
    let repo = TestRepo::init(suite.scenario("past"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    repo.file("Cargo.toml", manifest("demo", "0.4.5"));
    let _ = repo.commit("chore: start");
    repo.file("Cargo.toml", manifest("demo", "0.4.6"));
    let _ = repo.commit("chore(release): demo 0.4.6");
    repo.file("README", "later\n");
    let head = repo.commit("docs: later");
    on_github(repo.path());
    let server = github_without_releases(&[]).await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` when HEAD is past the version commit")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_head_past_version_commit", written);
    assert_eq!(
        report["unreleased"],
        serde_json::json!([row("demo", "0.4.6", &head)])
    );
}

/// A release tag at an older commit at the same version does not move the plan.
/// The commit `A` set `demo` to 0.4.6 and carries the tag, and no Release
/// exists.
/// HEAD is the commit `B` on top, so the plan has the version at `B`.
#[tokio::test]
async fn a_tag_at_an_older_commit_still_plans_head() {
    let suite = Suite::new("status-tag-older-commit");
    let repo = TestRepo::init(suite.scenario("tag-older"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    repo.file("Cargo.toml", manifest("demo", "0.4.5"));
    let _ = repo.commit("chore: start");
    repo.file("Cargo.toml", manifest("demo", "0.4.6"));
    let set = repo.commit("chore(release): demo 0.4.6");
    repo.file("README", "later\n");
    let head = repo.commit("docs: later");
    on_github(repo.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": "refs/tags/v0.4.6",
            "node_id": "R",
            "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v0.4.6",
            "object": {
                "type": "commit",
                "sha": set,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{set}")
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(&head, "<head>")
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` when an older commit holds the tag with no Release")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_tag_older_commit_plans_head", written);
    assert_eq!(
        report["unreleased"],
        serde_json::json!([row("demo", "0.4.6", &head)])
    );
}

/// A target added after a release never reopens it: the commit `A` set
/// `demo` to 0.4.6 with no asset target, and its tag and published Release
/// exist there. HEAD `B` declares `linux-x64`, so the release is checked
/// against the config at `A`, which declares none, and nothing is pending.
#[tokio::test]
async fn a_target_added_after_the_release_does_not_reopen_it() {
    let suite = Suite::new("status-target-added-after-release");
    let repo = TestRepo::init(suite.scenario("target-added"));
    let config = indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
    "};
    let _ = common::write_config(repo.root(), config);
    repo.file("Cargo.toml", manifest("demo", "0.4.6"));
    let set = repo.commit("chore(release): demo 0.4.6");
    let _ = common::write_config(
        repo.root(),
        &formatdoc! {r#"
            {config}assets:
              build: ["true"]
              binary: out/{{bin}}
              linux-x64: {{}}
        "#},
    );
    let _ = repo.commit("ci: build a linux-x64 tarball");
    on_github(repo.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ref": "refs/tags/v0.4.6",
            "node_id": "R",
            "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v0.4.6",
            "object": {
                "type": "commit",
                "sha": set,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{set}")
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.4.6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": 1,
            "html_url": "https://github.com/acme/demo/releases/tag/v0.4.6",
            "tag_name": "v0.4.6",
            "draft": false,
            "immutable": false,
            "assets": []
        })))
        .mount(&server)
        .await;
    let (written, report) = plan_at_head(repo.path(), &server);
    let _guard = SnapshotScope::new()
        .literal(env!("CARGO_PKG_VERSION"), "<version>")
        .description("`status --github-output` after adding a target post-release")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("status_target_added_after_release", written);
    assert_eq!(report["unreleased"], serde_json::json!([]));
}

/// What `status` prints in a repository with no release to look up, whose
/// default branch `main` has `rules` for GitHub's answer to the rules read.
/// `demo` sits at `0.0.0`, which `status` leaves out before any lookup, so
/// only the rules and the token decide the output. With `token` set to `None`,
/// no request reaches GitHub.
async fn status_for_rules(token: Option<&str>, rules: ResponseTemplate) -> String {
    let suite = Suite::new("status-rules");
    let root = suite.scenario("rules");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.0.0"
        "#},
    );
    common::on_default_branch(&root);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/rules/branches/main"))
        .respond_with(rules)
        .mount(&server)
        .await;
    let mut command = common::verctl();
    command
        .current_dir(root.path())
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_API_URL", server.uri())
        .env("VERCTL_DEFAULT_BRANCH", "main")
        .env("COLUMNS", "400")
        .args(["status", "--format", "pretty", "--color", "never"]);
    if let Some(token) = token {
        command.env("GITHUB_TOKEN", token);
    }
    let output = command.output().expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8")
}

/// GitHub's answer to the rules read, from a recorded file.
fn rules(recorded: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(recorded.to_owned(), "application/json")
}

/// Recorded branch-rules payloads under `tests/testdata/rules/` decide the
/// reported enforcement level and gate status.
#[test]
fn status_names_enforcement_from_rules_fixtures() {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    insta::glob!("../testdata/rules", "*.json", |path| {
        let recorded = fs::read_to_string(path).expect("read rules fixture");
        let printed = runtime.block_on(status_for_rules(Some("test"), rules(&recorded)));
        insta::assert_snapshot!(printed);
    });
}

/// Without a token no request reads the rules: enforcement is unknown, with
/// the reason, and `status` still succeeds.
#[tokio::test]
async fn status_shows_an_unknown_enforcement_without_a_token() {
    let printed = status_for_rules(None, rules(&common::rules_fixture("merge-queue.json"))).await;
    assert_eq!(
        printed,
        indoc! {"
                pending  0
                 assets  none
             unreleased  not checked (no GITHUB_TOKEN or GH_TOKEN)
            enforcement  unknown (no GITHUB_TOKEN or GH_TOKEN)
        "}
    );
}

/// `status --github-output` writes `crates-io=true` when a package publishes
/// to crates.io and `crates-io=false` for release-only or custom-registry
/// packages.
#[tokio::test]
async fn status_github_output_reports_crates_io_presence() {
    let suite = Suite::new("status-crates-io-presence");
    let index = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/.+"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&index)
        .await;
    let github = github_without_releases(&[]).await;

    for (name, config_yaml, expected) in [
        (
            "crates-io",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
            "},
            "crates-io=true",
        ),
        (
            "none",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    publisher: none
            "},
            "crates-io=false",
        ),
        (
            "custom",
            indoc! {r#"
                packages:
                  - name: demo
                    path: Cargo.toml
                    query: ["true"]
            "#},
            "crates-io=false",
        ),
    ] {
        let repo = TestRepo::init(suite.scenario(name));
        let _ = common::write_config(repo.root(), config_yaml);
        repo.file("Cargo.toml", manifest("demo", "0.0.0"));
        let _ = repo.commit("chore: init");
        on_github(repo.path());
        let out = repo.path().join("github-output");
        let output = common::verctl()
            .current_dir(repo.path())
            .env("GITHUB_TOKEN", "test")
            .env("GITHUB_REPOSITORY", "acme/demo")
            .env("GITHUB_API_URL", github.uri())
            .args([
                "status",
                "--crates-io-index",
                &index.uri(),
                "--github-output",
                out.to_str().expect("utf-8"),
            ])
            .output()
            .expect("spawn");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let written = repo.root().read("github-output");
        assert!(
            written.lines().any(|line| line == expected),
            "expected `{expected}` in: {written}"
        );
    }
}
