use std::process::Output;

use indoc::indoc;
use verctl::docs;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;
use crate::common::{SnapshotScope, Suite, TestRepo, demo_root};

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
