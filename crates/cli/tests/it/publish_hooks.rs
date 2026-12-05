//! End-to-end tests for `publish.before` and `publish.after` hooks (`VER-034`).

use std::path::Path;
use std::process::Output;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use serde_json::{Value, json};
use verctl::config::Config;
use wiremock::MockServer;

use crate::common::mocks::mount_empty_release as mount_empty_tag_release;
use crate::common::{self, Suite, TestRepo, write_exec};

const TAG: &str = "v1.2.0";

async fn mount_empty_release(server: &MockServer, head: &str) {
    mount_empty_tag_release(server, TAG, head).await;
}

fn plant_repo<'suite>(
    suite: &'suite Suite,
    name: &str,
    config_yaml: &str,
) -> (TestRepo<'suite>, String) {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(repo.root(), config_yaml);
    repo.file("packages/alpha/VERSION", "1.2.0\n")
        .file("packages/beta/VERSION", "1.2.0\n")
        .file(
            "packages/alpha/CHANGELOG.md",
            indoc! {"
                # Changelog

                ## alpha 1.2.0

                - Alpha release.
            "},
        )
        .file(
            "packages/beta/CHANGELOG.md",
            indoc! {"
                # Changelog

                ## beta 1.2.0

                - Beta release.
            "},
        );
    let head = repo.commit("release 1.2.0");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &head]);
    (repo, head)
}

fn run_release(root: &Path, server: &MockServer, extra_args: &[&str]) -> Output {
    common::off_actions()
        .current_dir(root)
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_TOKEN", "gh-secret")
        .env("VERCTL_REGISTRY_TOKEN", "reg-secret")
        .env("VERCTL_OWNER_TOKEN", "owner-secret")
        .env("GITHUB_API_URL", server.uri())
        .arg("release")
        .args(extra_args)
        .output()
        .unwrap()
}

fn hook_config(before: &Path, after: &Path, publisher: &Path) -> String {
    formatdoc! {r#"
        release_checks: []
        publishers:
          fake:
            argv: ["{publisher}", "{{path}}"]
        publish:
          before: ["{before}"]
          after: ["{after}"]
        packages:
          - name: alpha
            path: packages/alpha/VERSION
            publisher: fake
          - name: beta
            path: packages/beta/VERSION
            publisher: fake
    "#,
        publisher = publisher.display(),
        before = before.display(),
        after = after.display(),
    }
}

#[tokio::test]
async fn publish_before_and_after_run_in_order_with_resolved_packages_and_no_tokens() {
    let suite = Suite::new("publish-hooks-order");
    let tools = suite.scenario("tools");
    let log = tools.path().join("events.log");
    let before_json = tools.path().join("before.json");
    let after_json = tools.path().join("after.json");

    let before = write_exec(
        &tools,
        "before.sh",
        &formatdoc! {r#"
            #!/bin/sh
            set -eu
            printf 'before:%s:%s:%s\n' "${{GITHUB_TOKEN:-}}" "${{VERCTL_REGISTRY_TOKEN:-}}" "${{VERCTL_OWNER_TOKEN:-}}" >> "{log}"
            printf '%s' "$VERCTL_PUBLISH_PACKAGES" > "{before_json}"
        "#, log = log.display(), before_json = before_json.display()},
    );
    let after = write_exec(
        &tools,
        "after.sh",
        &formatdoc! {r#"
            #!/bin/sh
            set -eu
            printf 'after:%s:%s:%s\n' "${{GITHUB_TOKEN:-}}" "${{VERCTL_REGISTRY_TOKEN:-}}" "${{VERCTL_OWNER_TOKEN:-}}" >> "{log}"
            printf '%s' "$VERCTL_PUBLISH_PACKAGES" > "{after_json}"
        "#, log = log.display(), after_json = after_json.display()},
    );
    let publisher = write_exec(
        &tools,
        "pub.sh",
        &formatdoc! {r#"
            #!/bin/sh
            set -eu
            printf 'publish:%s\n' "$1" >> "{log}"
        "#, log = log.display()},
    );

    let (repo, head) = plant_repo(&suite, "repo", &hook_config(&before, &after, &publisher));
    let server = MockServer::start().await;
    mount_empty_release(&server, &head).await;

    let output = run_release(repo.path(), &server, &[]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let lines: Vec<String> = tools
        .read("events.log")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(lines[0], "before:::");
    assert!(lines[1].starts_with("publish:") && lines[1].ends_with("packages/alpha/VERSION"));
    assert!(lines[2].starts_with("publish:") && lines[2].ends_with("packages/beta/VERSION"));
    assert_eq!(lines[3], "after:::");

    let expected = json!([
        {
            "name": "alpha",
            "version": "1.2.0",
            "path": "packages/alpha/VERSION",
            "publisher": "fake"
        },
        {
            "name": "beta",
            "version": "1.2.0",
            "path": "packages/beta/VERSION",
            "publisher": "fake"
        }
    ]);
    let before_payload: Value = serde_json::from_str(&tools.read("before.json")).unwrap();
    let after_payload: Value = serde_json::from_str(&tools.read("after.json")).unwrap();
    assert_eq!(before_payload, expected);
    assert_eq!(after_payload, expected);
}

#[tokio::test]
async fn publish_before_failure_stops_before_uploads_and_creates_no_release() {
    let suite = Suite::new("publish-hooks-before-fail");
    let tools = suite.scenario("tools");
    let log = tools.path().join("events.log");

    let before = write_exec(
        &tools,
        "before.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'before\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    let after = write_exec(
        &tools,
        "after.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'after\n' >> "{log}"
        "#, log = log.display()},
    );
    let publisher = write_exec(
        &tools,
        "pub.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'publish\n' >> "{log}"
        "#, log = log.display()},
    );

    let (repo, head) = plant_repo(&suite, "repo", &hook_config(&before, &after, &publisher));
    let server = MockServer::start().await;
    mount_empty_release(&server, &head).await;

    let output = run_release(repo.path(), &server, &[]);
    assert!(!output.status.success(), "expected publish.before failure");
    assert_eq!(tools.read("events.log").trim(), "before");
    let requests = server.received_requests().await.unwrap();
    assert!(
        !requests.iter().any(|req| req.method.as_str() == "POST"),
        "publish.before failure must create no draft Release"
    );
}

#[tokio::test]
async fn publish_after_failure_leaves_draft_unpublished_without_tag() {
    let suite = Suite::new("publish-hooks-after-fail");
    let tools = suite.scenario("tools");
    let log = tools.path().join("events.log");

    let before = write_exec(
        &tools,
        "before.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'before\n' >> "{log}"
        "#, log = log.display()},
    );
    let after = write_exec(
        &tools,
        "after.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'after\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    let publisher = write_exec(
        &tools,
        "pub.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'publish\n' >> "{log}"
        "#, log = log.display()},
    );

    let (repo, head) = plant_repo(&suite, "repo", &hook_config(&before, &after, &publisher));
    let server = MockServer::start().await;
    mount_empty_release(&server, &head).await;

    let output = run_release(repo.path(), &server, &[]);
    assert!(!output.status.success(), "expected publish.after failure");
    let requests = server.received_requests().await.unwrap();
    let patches: Vec<Value> = requests
        .iter()
        .filter(|req| req.method.as_str() == "PATCH")
        .map(|req| serde_json::from_slice(&req.body).unwrap())
        .collect();
    assert_eq!(patches.len(), 1, "{patches:?}");
    assert_ne!(
        patches[0].get("draft"),
        Some(&json!(false)),
        "publish.after failure must not finalize the draft Release"
    );
    let body = patches[0]["body"].as_str().unwrap_or_default();
    assert!(body.contains("verctl:stop"), "{body}");
}

#[tokio::test]
async fn dry_run_skips_publish_before_and_after_hooks() {
    let suite = Suite::new("publish-hooks-dry-run");
    let tools = suite.scenario("tools");
    let log = tools.path().join("events.log");

    let before = write_exec(
        &tools,
        "before.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'before\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    let after = write_exec(
        &tools,
        "after.sh",
        &formatdoc! {r#"
            #!/bin/sh
            printf 'after\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    let publisher = write_exec(
        &tools,
        "pub.sh",
        indoc! {"
            #!/bin/sh
            exit 1
        "},
    );

    let (repo, head) = plant_repo(&suite, "repo", &hook_config(&before, &after, &publisher));
    let server = MockServer::start().await;
    mount_empty_release(&server, &head).await;

    let output = run_release(repo.path(), &server, &["--dry-run"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !tools.exists("events.log"),
        "dry run must execute neither publish hook"
    );
}

#[test]
fn config_parses_publish_hook_argv() {
    let ok = Config::parse(indoc! {"
        publish:
          before: [mise, run, check-tarballs]
          after: [mise, run, smoke-registry]
        packages:
          - name: demo
            path: VERSION
    "})
    .expect("valid publish hooks");
    assert_eq!(
        ok.publish.before.as_deref(),
        Some(
            &[
                "mise".to_owned(),
                "run".to_owned(),
                "check-tarballs".to_owned()
            ][..]
        )
    );
    assert_eq!(
        ok.publish.after.as_deref(),
        Some(
            &[
                "mise".to_owned(),
                "run".to_owned(),
                "smoke-registry".to_owned()
            ][..]
        )
    );
}

#[rstest]
#[case::empty_before(
    indoc! {"
        publish:
          before: []
        packages:
          - name: demo
            path: VERSION
    "},
    "publish.before"
)]
#[case::blank_after(
    indoc! {r#"
        publish:
          after: [""]
        packages:
          - name: demo
            path: VERSION
    "#},
    "publish.after"
)]
#[case::unknown_key(
    indoc! {"
        publish:
          during: [echo]
        packages:
          - name: demo
            path: VERSION
    "},
    "during"
)]
fn config_rejects_invalid_publish_hooks(#[case] yaml: &str, #[case] expected: &str) {
    let error = Config::parse(yaml).expect_err("invalid publish hook config");
    assert!(format!("{error:#}").contains(expected), "{error:#}");
}
