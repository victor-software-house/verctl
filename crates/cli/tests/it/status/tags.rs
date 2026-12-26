use std::process::Output;

use indoc::indoc;
use insta::{Settings, assert_snapshot};
use rstest::{Context, rstest};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{github_without_releases, on_github, plan_at_head, row};
use crate::common;
use crate::common::{Suite, TestRepo, cargo_manifest as manifest};

/// What `status` prints in a repository with no release to look up, whose
/// default branch `main` has `rules` for GitHub's answer to the rules read.
/// `demo` sits at `0.0.0`, which `status` leaves out before any lookup, so
/// only the rules and the token decide the output. With `token` set to `None`,
/// no request reaches GitHub.
pub(super) async fn status_for_rules(token: Option<&str>, rules: ResponseTemplate) -> String {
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
pub(super) fn rules(recorded: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(recorded.to_owned(), "application/json")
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

/// `status --github-output` writes `crates-io=true` when a package publishes
/// to crates.io and `crates-io=false` for release-only or custom-registry
/// packages.
#[rstest]
#[case::crates_io(
    "crates-io",
    indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
    "},
    "crates-io=true",
)]
#[case::none(
    "none",
    indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
    "},
    "crates-io=false",
)]
#[case::custom(
    "custom",
    indoc! {r#"
        packages:
          - name: demo
            path: Cargo.toml
            query: ["true"]
    "#},
    "crates-io=false",
)]
#[tokio::test]
async fn status_github_output_reports_crates_io_presence(
    #[case] name: &str,
    #[case] config_yaml: &str,
    #[case] expected: &str,
) {
    let suite = Suite::new(&format!("status-crates-io-presence-{name}"));
    let index = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/.+"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&index)
        .await;
    let github = github_without_releases(&[]).await;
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

fn tag_snapshot_settings(suffix: &str) -> Settings {
    let mut settings = Settings::clone_current();
    settings.set_snapshot_suffix(suffix);
    settings
}

/// A release tag that GitHub reports on another commit or on a non-commit
/// object is a wrong answer. It is not a lookup that could not run, so
/// `status` fails on it even without `--github-output`.
#[rstest]
#[case::misplaced_commit("commit", "1111111111111111111111111111111111111111")]
#[case::tag_on_tree("tree", "2222222222222222222222222222222222222222")]
#[tokio::test]
async fn an_invalid_release_tag_fails_status(#[case] kind: &str, #[case] sha: &str) {
    let output = status_with_tag_lookup(tag_ref(kind, sha)).await;
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut settings = tag_snapshot_settings(kind);
    settings.add_filter(r"\b[0-9a-f]{40}\b", "<sha>");
    settings.bind(|| assert_snapshot!(stderr.trim()));
}

/// A 401 is GitHub's answer to a bad token, and a 403 without a spent rate
/// limit is a refusal. The operator has to fix either, so `status` fails on
/// them rather than reporting the check as not run.
#[rstest]
#[case::unauthorized(401)]
#[case::forbidden(403)]
#[tokio::test]
async fn a_rejected_token_fails_status(#[case] status: u16) {
    let output = status_with_tag_lookup(ResponseTemplate::new(status).set_body_json(
        serde_json::json!({
            "message": "Bad credentials",
            "documentation_url": "https://docs.github.com/rest"
        }),
    ))
    .await;
    assert!(!output.status.success(), "{status}: {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    tag_snapshot_settings(&status.to_string()).bind(|| assert_snapshot!(stderr.trim()));
}

/// A 5xx, even an HTML page from a proxy, is no answer. A spent rate limit is
/// none either: a 429, or a 403 with `x-ratelimit-remaining: 0`. In both
/// cases `status` reports the check as not run.
#[rstest]
#[case::bad_gateway(
    ResponseTemplate::new(502).set_body_raw("<html><body>Bad gateway</body></html>", "text/html")
)]
#[case::too_many_requests(ResponseTemplate::new(429))]
#[case::rate_limit_exhausted(
    ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0")
)]
#[tokio::test]
async fn a_github_that_cannot_answer_now_leaves_unreleased_unchecked(
    #[context] ctx: Context,
    #[case] answer: ResponseTemplate,
) {
    let output = status_with_tag_lookup(answer).await;
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(value["unreleased"].is_null(), "{value}");
    let reason = value["unreleased_unchecked"].as_str().expect("reason");
    let mut settings = tag_snapshot_settings(ctx.description.expect("case description"));
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| assert_snapshot!(reason));
}
