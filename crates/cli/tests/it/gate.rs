//! The release gate of `check registry`, through the binary, against a
//! recorded GitHub and crates.io.
//! A pull request or merge group fails while the default branch has an
//! unreleased version, and any other event only reports it.
//! The `verctl: bypass-gate` label bypasses the release gate alone.

mod zero_post_tag;

use std::process::Output;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::mocks::github_not_found as not_found;
use crate::common::{self, Root, Suite, cargo_manifest, off_actions, printed, raw_output};

/// The workflow file the gate waits for: `release_workflow`'s default.
const RUNS: &str = "/repos/acme/demo/actions/workflows/release.yml/runs";

fn manifest(version: &str) -> String {
    cargo_manifest("demo", version)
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
pub(super) async fn runs(server: &MockServer, tip: &str, statuses: &[&str], times: Option<u64>) {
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
pub(super) async fn crates_io(listed: &[&str], owners: &[&str]) -> (MockServer, MockServer) {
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

/// Mount `GET /repos/acme/demo/pulls/{number}` returning `labels`.
async fn mount_pull_labels(server: &MockServer, number: u64, labels: &[&str]) {
    let entries: Vec<Value> = labels
        .iter()
        .enumerate()
        .map(
            |(id, name)| json!({ "id": id + 1, "name": name, "color": "ededed", "default": false }),
        )
        .collect();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/pulls/{number}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": number,
            "labels": entries,
        })))
        .mount(server)
        .await;
}

/// Mount 404 responses on `index` and `api` for a crate not yet published.
pub(super) async fn mount_absent_crate(
    index: &MockServer,
    api: &MockServer,
    index_path: &str,
    name: &str,
) {
    Mock::given(method("GET"))
        .and(path(index_path))
        .respond_with(ResponseTemplate::new(404))
        .mount(index)
        .await;
    for route in [
        format!("/crates/{name}"),
        format!("/crates/{name}/owners"),
        format!("/crates/{name}/versions"),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(404))
            .mount(api)
            .await;
    }
}

/// An Actions event: its name, and the payload at `GITHUB_EVENT_PATH`.
pub(super) struct Event {
    pub(super) name: &'static str,
    pub(super) payload: Value,
}

/// A `pull_request` event for pull request 7, labelled `labels`, whose
/// repository's default branch is `main`.
pub(super) fn pull_request(labels: &[&str]) -> Event {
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
pub(super) fn check(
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
    mount_pull_labels(&github, 7, &[]).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(&suite, &repo, &github, &registry, &pull_request(&[]), &[]);
    assert!(!output.status.success(), "{output:?}");
    insta::assert_snapshot!(raw_output(&output), @"
    registry	failed, blocked by 1 incomplete release(s)

    crate	state	owners	trusted
    demo	ok	any-victor	not trusted

    warning	demo: owner proof skipped; set owners in .config/ver.toml to prove them

    error	`demo@0.4.0` is not fully released on the default branch; finish or repair that release first, label a release-plumbing repair PR `verctl: repair-release`, or label this pull request `verctl: bypass-gate` for a release that can never complete
    ");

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

/// Any non-`completed` release workflow status (`in_progress`, `requested`, or
/// a future GitHub status) counts as running: the check waits until the run
/// completes and exits zero once the release is published.
#[rstest]
#[case::in_progress("in_progress")]
#[case::requested("requested")]
#[case::unknown_status("a_status_github_adds_later")]
#[tokio::test]
async fn a_running_release_status_is_waited_for(#[case] initial_status: &str) {
    let suite = Suite::new(&format!("gate-wait-{initial_status}"));
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Published { head: tip.clone() }).await;
    runs(&github, &tip, &[initial_status], Some(1)).await;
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
    insta::assert_snapshot!(raw_output(&output), @"ver: the release run https://github.com/acme/demo/actions/runs/1 was still running when the 1-second limit of --release-wait (VERCTL_RELEASE_WAIT) ran out; rerun this check once it ends, or raise the limit");
}

/// The label bypasses the release gate with a notice that names it and the
/// pending release, reading live labels from the API even when the event
/// payload snapshot carries no labels.
#[tokio::test]
async fn the_bypass_label_bypasses_the_release_gate() {
    let suite = Suite::new("gate-bypass-passes");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    mount_pull_labels(&github, 7, &[LABEL]).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;
    let output = check(&suite, &repo, &github, &registry, &pull_request(&[]), &[]);
    assert!(output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains(&format!(
            "`demo@0.4.0` is not fully released on the default branch; the label `{LABEL}` bypasses the release gate"
        )),
        "{said}"
    );
    let seen = paths(&github).await;
    assert!(
        seen.iter().any(|seen| seen == "/repos/acme/demo/pulls/7"),
        "{seen:?}"
    );
}

/// A missing owner still fails the check even when the bypass label is present.
#[tokio::test]
async fn the_bypass_label_still_fails_missing_owner() {
    let suite = Suite::new("gate-bypass-missing-owner");
    let (repo, tip) = repository(&suite, "repo", "owners: [any-victor]\n", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    mount_pull_labels(&github, 7, &[LABEL]).await;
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
    insta::assert_snapshot!(raw_output(&output), @"
    registry	failed, 1 of 1 crate(s)

    crate	state	owners	trusted
    demo	lacks owner	alice	not trusted

    warning	`demo@0.4.0` is not fully released on the default branch; the label `verctl: bypass-gate` bypasses the release gate

    error	demo: lacks owner any-victor on crates.io, which lists alice; add it with `cargo owner --add`, or change owners in .config/ver.toml
    ");
}

/// A merge group names its pull request in its head ref, and the labels come
/// from the API.
#[tokio::test]
async fn a_merge_group_reads_the_label_of_its_pull_request() {
    let suite = Suite::new("gate-merge-group");
    let (repo, tip) = repository(&suite, "repo", "", "0.4.0");
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    mount_pull_labels(&github, 7, &[LABEL]).await;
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
    insta::assert_snapshot!(raw_output(&output), @"
    registry	ok, 1 crate(s)

    crate	state	owners	trusted
    demo	ok	any-victor	not trusted

    warning	demo: owner proof skipped; set owners in .config/ver.toml to prove them

    warning	`demo@0.4.0` is not fully released on the default branch; a pull request or merge group fails on it, and this run only reports it
    ");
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
    mount_pull_labels(&github, 7, &[REPAIR_LABEL]).await;
    let registry = crates_io(&["0.3.0"], &["any-victor"]).await;

    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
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

    let pretty = check(&suite, &repo, &github, &registry, &pull_request(&[]), &[]);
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
    mount_pull_labels(&github, 7, &[REPAIR_LABEL]).await;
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
    mount_pull_labels(&github, 7, &[REPAIR_LABEL]).await;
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
    insta::assert_snapshot!(raw_output(&output), @"ver: label `verctl: repair-release` only applies to release-plumbing changes, not: src/lib.rs; move those edits to another pull request, or label this pull request `verctl: bypass-gate` for a release that can never complete");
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
    mount_pull_labels(&github, 7, &[REPAIR_LABEL]).await;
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
    insta::assert_snapshot!(raw_output(&output), @"
    registry	failed, 1 of 1 crate(s)

    crate	state	owners	trusted
    demo	lacks owner	alice	not trusted

    warning	`demo@0.4.0` is not fully released on the default branch; the label `verctl: repair-release` admits this release-plumbing repair pull request

    error	demo: lacks owner any-victor on crates.io, which lists alice; add it with `cargo owner --add`, or change owners in .config/ver.toml
    ");
}

/// A release-plumbing repair PR passes when a workspace crate on the default
/// branch is missing from crates.io awaiting first-publish bootstrap,
/// reporting it as `new` with a repair notice instead of deadlocking the
/// repair PR.
#[tokio::test]
async fn a_repair_pr_admits_missing_crate_awaiting_bootstrap() {
    let suite = Suite::new("gate-repair-missing-crate");
    let repo = suite.scenario("repo");
    let _ = common::write_config(
        &repo,
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["demo", "demo-cli"]

            [workspace.package]
            version = "0.4.0"
            edition = "2024"
        "#},
    );
    repo.file("demo/Cargo.toml", cargo_manifest("demo", "0.4.0"));
    repo.file("demo/src/lib.rs", "");
    repo.file("demo-cli/Cargo.toml", cargo_manifest("demo-cli", "0.4.0"));
    repo.file("demo-cli/src/lib.rs", "");
    common::on_default_branch(&repo);
    let tip = common::git(repo.path(), &["rev-parse", "HEAD"]);
    repo.file(
        "mise.release.toml",
        indoc! {r#"
            [tools]
            packslip = "1.11.5"
        "#},
    );
    common::git(repo.path(), &["add", "-A"]);
    common::git(
        repo.path(),
        &["commit", "-q", "-m", "fix: pin packslip in release env"],
    );
    let github = github_with(&Release::Missing).await;
    runs(&github, &tip, &[], None).await;
    mount_pull_labels(&github, 7, &[REPAIR_LABEL]).await;
    let (index, api) = crates_io(&["0.3.0"], &["any-victor"]).await;
    mount_absent_crate(&index, &api, "/de/mo/demo-cli", "demo-cli").await;
    let registry = (index, api);

    let output = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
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
    assert_eq!(parsed["checks"][0]["crates"][0]["name"], "demo");
    assert_eq!(parsed["checks"][0]["crates"][0]["state"], "present");
    assert_eq!(parsed["checks"][0]["crates"][1]["name"], "demo-cli");
    assert_eq!(parsed["checks"][0]["crates"][1]["state"], "new");
    assert_eq!(parsed["checks"][0]["crates"][1]["origin"], "default-branch");

    let pretty = check(&suite, &repo, &github, &registry, &pull_request(&[]), &[]);
    assert!(pretty.status.success(), "{pretty:?}");
    let said = printed(&pretty);
    assert!(
        said.contains(
            "demo-cli: not on crates.io yet; finish repairing the release and run `verctl release bootstrap demo-cli`"
        ),
        "{said}"
    );
}
