//! The release gate of `check registry`, through the binary, against a
//! recorded GitHub and crates.io.
//! A pull request or merge group fails while the default branch has an
//! unreleased version, and any other event only reports it.
//! The `verctl: bypass-gate` label bypasses the release gate alone.

use std::env;
use std::process::{Command, Output};

use indoc::formatdoc;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{self, Root, Suite};

/// The workflow file the gate waits for: `release_workflow`'s default.
const RUNS: &str = "/repos/acme/demo/actions/workflows/release.yml/runs";

fn manifest(version: &str) -> String {
    formatdoc! {r#"
        [package]
        name = "demo"
        version = "{version}"
    "#}
}

/// A repository whose default branch has `demo` at `version`, with `top`
/// before the packages in `.ctl/ver.yaml`. Returns the directory and the tip
/// of `main`.
fn repository<'suite>(
    suite: &'suite Suite,
    name: &str,
    top: &str,
    version: &str,
) -> (Root<'suite>, String) {
    let dir = suite.scenario(name);
    let _ = common::write_config(
        &dir,
        &formatdoc! {"
            {top}packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    dir.file("Cargo.toml", manifest(version));
    common::on_default_branch(&dir);
    let tip = common::git(dir.path(), &["rev-parse", "HEAD"]);
    (dir, tip)
}

fn not_found() -> ResponseTemplate {
    ResponseTemplate::new(404).set_body_json(json!({
        "message": "Not Found",
        "documentation_url": "https://docs.github.com",
    }))
}

/// What GitHub has for the release of `demo` `0.4.0`.
enum Release {
    /// No tag and no Release.
    Missing,
    /// A published Release whose tag names `head`.
    Published { head: String },
}

/// A GitHub that answers the lookups of tag `v0.4.0` as `release` shows.
async fn github_with(release: &Release) -> MockServer {
    let server = MockServer::start().await;
    match release {
        Release::Missing => {
            for route in [
                "/repos/acme/demo/git/ref/tags/v0.4.0",
                "/repos/acme/demo/releases/tags/v0.4.0",
            ] {
                Mock::given(method("GET"))
                    .and(path(route))
                    .respond_with(not_found())
                    .mount(&server)
                    .await;
            }
            Mock::given(method("GET"))
                .and(path("/repos/acme/demo/releases"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(&server)
                .await;
        }
        Release::Published { head } => {
            Mock::given(method("GET"))
                .and(path("/repos/acme/demo/git/ref/tags/v0.4.0"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "ref": "refs/tags/v0.4.0",
                    "node_id": "R",
                    "url": "https://api.github.com/repos/acme/demo/git/refs/tags/v0.4.0",
                    "object": {
                        "type": "commit",
                        "sha": head,
                        "url": format!("https://api.github.com/repos/acme/demo/git/commits/{head}"),
                    },
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/repos/acme/demo/releases/tags/v0.4.0"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": 1,
                    "html_url": "https://github.com/acme/demo/releases/tag/v0.4.0",
                    "tag_name": "v0.4.0",
                    "draft": false,
                    "immutable": false,
                    "assets": [],
                })))
                .mount(&server)
                .await;
        }
    }
    server
}

/// GitHub lists one run of `release.yml` at `tip` per entry of `statuses`,
/// for the next `times` reads, or for every read with `None`.
async fn runs(server: &MockServer, tip: &str, statuses: &[&str], times: Option<u64>) {
    let listed: Vec<Value> = statuses
        .iter()
        .enumerate()
        .map(|(id, status)| {
            json!({
                "id": id + 1,
                "html_url": format!("https://github.com/acme/demo/actions/runs/{}", id + 1),
                "head_sha": tip,
                "status": status,
            })
        })
        .collect();
    let mock = Mock::given(method("GET"))
        .and(path(RUNS))
        .and(query_param("head_sha", tip))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": listed.len(),
            "workflow_runs": listed,
        })));
    match times {
        Some(times) => mock.up_to_n_times(times).mount(server).await,
        None => mock.mount(server).await,
    }
}

/// A crates.io whose index lists the `listed` versions of `demo`, and whose
/// API lists `owners` as its user owners. Two servers, so a test can tell
/// which one a request reached.
async fn crates_io(listed: &[&str], owners: &[&str]) -> (MockServer, MockServer) {
    let index = MockServer::start().await;
    let lines: Vec<String> = listed
        .iter()
        .map(|version| json!({ "name": "demo", "vers": version }).to_string())
        .collect();
    Mock::given(method("GET"))
        .and(path("/de/mo/demo"))
        .respond_with(ResponseTemplate::new(200).set_body_string(lines.join("\n")))
        .mount(&index)
        .await;
    let api = MockServer::start().await;
    let users: Vec<Value> = owners
        .iter()
        .enumerate()
        .map(|(id, login)| {
            json!({
                "id": id,
                "login": login,
                "kind": "user",
                "url": format!("https://github.com/{login}"),
                "name": null,
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/crates/demo"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo/owners"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "users": users })))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo/versions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": [{ "num": "0.3.0", "trustpub_data": null }],
            "meta": { "total": 1, "next_page": null },
        })))
        .mount(&api)
        .await;
    (index, api)
}

/// verctl with no host `CI` or `GITHUB_*` variable, so each run sees only
/// the GitHub the test sets.
fn off_actions() -> Command {
    let mut command = common::verctl();
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|key| key == "CI" || key.starts_with("GITHUB_"))
        {
            command.env_remove(key);
        }
    }
    command
}

/// An Actions event: its name, and the payload at `GITHUB_EVENT_PATH`.
struct Event {
    name: &'static str,
    payload: Value,
}

/// A `pull_request` event for pull request 7, labelled `labels`, whose
/// repository's default branch is `main`.
fn pull_request(labels: &[&str]) -> Event {
    Event {
        name: "pull_request",
        payload: json!({
            "repository": { "default_branch": "main" },
            "pull_request": {
                "number": 7,
                "labels": labels.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
            },
        }),
    }
}

/// A `merge_group` event whose group has pull request 7.
fn merge_group() -> Event {
    Event {
        name: "merge_group",
        payload: json!({
            "repository": { "default_branch": "main" },
            "merge_group": {
                "head_ref": "refs/heads/gh-readonly-queue/main/pr-7-0123456789abcdef",
            },
        }),
    }
}

/// `check registry` with `args` in `root`, as `event` runs it, against
/// `github` and `crates_io`. The report is laid out wide, so no message wraps
/// inside a word.
fn check(
    suite: &Suite,
    root: &Root<'_>,
    github: &MockServer,
    (index, api): &(MockServer, MockServer),
    event: &Event,
    args: &[&str],
) -> Output {
    let events = suite.scenario("events");
    let payload = events.file("event.json", event.payload.to_string());
    off_actions()
        .current_dir(root.path())
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_API_URL", github.uri())
        .env("GITHUB_EVENT_NAME", event.name)
        .env("GITHUB_EVENT_PATH", payload)
        .env("COLUMNS", "400")
        .args(["--color", "never", "check", "registry"])
        .arg("--crates-io-index")
        .arg(index.uri())
        .arg("--crates-io-api")
        .arg(api.uri())
        .args(args)
        .output()
        .unwrap()
}

/// Combined stdout and stderr of `output`, uncollapsed, for snapshot review.
fn raw_output(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// stdout and stderr of `output`, with every run of whitespace one space, so
/// a message the terminal wraps still reads as one line.
fn printed(output: &Output) -> String {
    raw_output(output)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The paths of the requests `server` received, in order.
async fn paths(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.url.path().to_owned())
        .collect()
}

const LABEL: &str = "verctl: bypass-gate";
const REPAIR_LABEL: &str = "verctl: repair-release";

/// `main` has `demo` `0.4.0`, crates.io does not list it, and no release
/// run is active: another pull request fails naming `demo@0.4.0`.
#[tokio::test]
async fn a_pull_request_blocks_on_a_partial_release() {
    let suite = Suite::new("gate-partial-release");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(&suite, &repo, &github, &registry, &pull_request(&[]), &[]);
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("gate_pull_request_blocked", raw_output(&output));

    let json_output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
        &["--format", "json"],
    );
    assert!(!json_output.status.success(), "{json_output:?}");
    let raw = String::from_utf8_lossy(&json_output.stderr);
    let parsed: Value = serde_json::from_str(&raw).expect("JSON error report");
    assert_eq!(
        parsed["checks"][0]["gate"],
        json!({
            "state": "blocked",
            "pending": [{ "name": "demo", "version": "0.4.0" }],
        })
    );
    assert_eq!(parsed["checks"][0]["crates"][0]["origin"], "default-branch");
    assert_eq!(
        parsed["checks"][0]["crates"][0]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.as_str() == "origin")
            .count(),
        1
    );
}

/// A release run at the tip of `main` is in progress on the first read and
/// has ended on the second, and the release is complete by then: the check
/// waits for it and exits zero.
#[tokio::test]
async fn a_running_release_is_waited_for() {
    let suite = Suite::new("gate-running-release");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Published { head: tip.clone() }).await;
    runs(&github, &tip, &["in_progress"], Some(1)).await;
    runs(&github, &tip, &["completed"], None).await;
    let registry = crates_io(&["0.4.0"], &["any-victor"]).await;
    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
        &["--release-wait", "2"],
    );
    assert!(output.status.success(), "{output:?}");
    let seen = paths(&github).await;
    assert_eq!(
        seen.iter().filter(|seen| *seen == RUNS).count(),
        2,
        "{seen:?}"
    );
}

/// A release run GitHub has `requested`, not yet queued, is as much a running
/// release as one in progress: the check waits for it, and exits zero once it
/// has ended and the release is complete.
#[tokio::test]
async fn a_requested_release_run_is_waited_for() {
    let suite = Suite::new("gate-requested-release");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Published { head: tip.clone() }).await;
    runs(&github, &tip, &["requested"], Some(1)).await;
    runs(&github, &tip, &["completed"], None).await;
    let registry = crates_io(&["0.4.0"], &["any-victor"]).await;
    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
        &["--release-wait", "2"],
    );
    assert!(output.status.success(), "{output:?}");
    let seen = paths(&github).await;
    assert_eq!(
        seen.iter().filter(|seen| *seen == RUNS).count(),
        2,
        "{seen:?}"
    );
}

/// A run whose status the code has never seen counts as running, as any
/// status but `completed` does: the check waits for it, and exits zero once
/// it has ended and the release is complete.
#[tokio::test]
async fn an_unknown_status_counts_as_running() {
    let suite = Suite::new("gate-unknown-status");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Published { head: tip.clone() }).await;
    runs(&github, &tip, &["a_status_github_adds_later"], Some(1)).await;
    runs(&github, &tip, &["completed"], None).await;
    let registry = crates_io(&["0.4.0"], &["any-victor"]).await;
    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
        &["--release-wait", "2"],
    );
    assert!(output.status.success(), "{output:?}");
    let seen = paths(&github).await;
    assert_eq!(
        seen.iter().filter(|seen| *seen == RUNS).count(),
        2,
        "{seen:?}"
    );
}

/// The release run is still in progress when the limit ends: the check fails
/// naming the run and the limit.
#[tokio::test]
async fn the_wait_runs_out() {
    let suite = Suite::new("gate-wait-timeout");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &["in_progress"], None).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
        &["--release-wait", "1"],
    );
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("gate_wait_runs_out", raw_output(&output));
}

/// The label bypasses the release gate with a notice that names it and the
/// pending release.
#[tokio::test]
async fn the_bypass_label_bypasses_the_release_gate() {
    let suite = Suite::new("gate-bypass-passes");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[LABEL]),
        &[],
    );
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains(&format!(
            "`demo@0.4.0` is not fully released on the default branch; the label `{LABEL}` bypasses the release gate"
        )),
        "{said}"
    );
}

/// A missing owner still fails the check even when the bypass label is present.
#[tokio::test]
async fn the_bypass_label_still_fails_missing_owner() {
    let suite = Suite::new("gate-bypass-missing-owner");
    let (repo, tip) = repository(&suite, "repo", "owners: [any-victor]\n", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["alice"]).await;
    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[LABEL]),
        &[],
    );
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("gate_bypass_missing_owner", raw_output(&output));
}

/// A merge group names its pull request in its head ref, and the labels come
/// from the API.
#[tokio::test]
async fn a_merge_group_reads_the_label_of_its_pull_request() {
    let suite = Suite::new("gate-merge-group");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 7,
            "labels": [{ "id": 1, "name": LABEL, "color": "ededed", "default": false }],
        })))
        .mount(&github)
        .await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(&suite, &repo, &github, &registry, &merge_group(), &[]);
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains(&format!("the label `{LABEL}` bypasses the release gate")),
        "{said}"
    );
    let seen = paths(&github).await;
    assert!(
        seen.iter().any(|seen| seen == "/repos/acme/demo/pulls/7"),
        "{seen:?}"
    );
}

/// The Version PR has `demo` `0.4.0` while `main` has `0.3.0`, and
/// crates.io lacks `0.4.0`: the pending release is not one the default branch
/// has, so the pull request does not block on it.
#[tokio::test]
async fn the_version_pr_does_not_block_on_its_own_versions() {
    let suite = Suite::new("gate-version-pr");
    let (repo, tip) = repository(&suite, "repo", "", "0.3.0");
    repo.file("Cargo.toml", manifest("0.4.0"));
    common::git(repo.path(), &["add", "-A"]);
    common::git(repo.path(), &["commit", "-q", "-m", "chore: version"]);
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(&suite, &repo, &github, &registry, &pull_request(&[]), &[]);
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(!said.contains("not fully released"), "{said}");
}

/// On a push the same pending release is an advisory notice: the check exits
/// zero, reports `"state": "advisory"` in JSON, and waits for no run.
#[tokio::test]
async fn a_push_only_reports_the_pending_release() {
    let suite = Suite::new("gate-push-advisory");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let push = Event {
        name: "push",
        payload: json!({ "repository": { "default_branch": "main" } }),
    };
    let output = check(&suite, &repo, &github, &registry, &push, &[]);
    assert!(output.status.success(), "{output:?}");
    insta::assert_snapshot!("gate_push_advisory", raw_output(&output));
    let seen = paths(&github).await;
    assert!(!seen.iter().any(|seen| seen == RUNS), "{seen:?}");

    let json_output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &push,
        &["--format", "json"],
    );
    assert!(json_output.status.success(), "{json_output:?}");
    let raw = String::from_utf8_lossy(&json_output.stdout);
    let parsed: Value = serde_json::from_str(&raw).expect("JSON report");
    assert_eq!(
        parsed["checks"][0]["gate"],
        json!({
            "state": "advisory",
            "pending": [{ "name": "demo", "version": "0.4.0" }],
        })
    );
}

#[tokio::test]
async fn a_release_plumbing_repair_pr_passes_the_gate_with_repair_label() {
    let suite = Suite::new("gate-repair-pr");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    repo.file("mise.toml", "min_version = \"2026.11.16\"\n");
    common::git(repo.path(), &["add", "-A"]);
    common::git(
        repo.path(),
        &["commit", "-q", "-m", "chore: bump verctl pin"],
    );
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;

    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[REPAIR_LABEL]),
        &["--format", "json"],
    );
    assert!(output.status.success(), "{output:?}");
    let raw = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&raw).expect("JSON report");
    assert_eq!(
        parsed["checks"][0]["gate"],
        json!({
            "state": "repairing",
            "pending": [{ "name": "demo", "version": "0.4.0" }],
        })
    );

    let pretty = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[REPAIR_LABEL]),
        &[],
    );
    assert!(pretty.status.success(), "{pretty:?}");
    let said = printed(&pretty);
    assert!(
        said.contains(&format!(
            "the label `{REPAIR_LABEL}` admits this release-plumbing repair pull request"
        )),
        "{said}"
    );
}

#[tokio::test]
async fn a_repair_labelled_merge_group_passes_when_only_plumbing_changed() {
    let suite = Suite::new("gate-repair-merge-group");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    repo.file("tasks/ver/ver", "#!/usr/bin/env bash\n");
    common::git(repo.path(), &["add", "-A"]);
    common::git(
        repo.path(),
        &["commit", "-q", "-m", "chore: update ver task"],
    );
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 7,
            "labels": [{ "id": 2, "name": REPAIR_LABEL, "color": "0e8a16", "default": false }],
        })))
        .mount(&github)
        .await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(&suite, &repo, &github, &registry, &merge_group(), &[]);
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(said.contains(REPAIR_LABEL), "{said}");
}

#[tokio::test]
async fn a_repair_label_is_refused_when_package_source_or_fragment_changed() {
    let suite = Suite::new("gate-repair-refused");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    repo.file("src/lib.rs", "pub fn x() {}\n");
    common::git(repo.path(), &["add", "-A"]);
    common::git(repo.path(), &["commit", "-q", "-m", "feat: touch source"]);
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;

    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[REPAIR_LABEL]),
        &[],
    );
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("gate_repair_refused", raw_output(&output));
}

#[tokio::test]
async fn the_repair_label_passes_the_gate_and_still_fails_missing_owner() {
    let suite = Suite::new("gate-repair-missing-owner");
    let (repo, tip) = repository(&suite, "repo", "owners: [any-victor]\n", "0.4.0");
    repo.file("mise.toml", "min_version = \"2026.11.16\"\n");
    common::git(repo.path(), &["add", "-A"]);
    common::git(
        repo.path(),
        &["commit", "-q", "-m", "chore: bump verctl pin"],
    );
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    let registry = crates_io(&["0.3.0"], &["alice"]).await;

    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[REPAIR_LABEL]),
        &[],
    );
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!("gate_repair_missing_owner", raw_output(&output));
}
