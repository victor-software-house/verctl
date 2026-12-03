//! End-to-end tests for `publish.before` and `publish.after` hooks (`VER-034`).

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::{env, fs};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use tempfile::TempDir;
use verctl::config::Config;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;

const TAG: &str = "v1.2.0";

fn not_found() -> ResponseTemplate {
    ResponseTemplate::new(404).set_body_json(json!({
        "message": "Not Found",
        "documentation_url": "https://docs.github.com"
    }))
}

#[derive(Clone, Copy)]
enum DraftState {
    Draft,
    Published,
}

fn release_payload(uri: &str, state: DraftState, head: &str) -> Value {
    let draft = matches!(state, DraftState::Draft);
    json!({
        "url": format!("{uri}/repos/acme/demo/releases/1"),
        "html_url": format!("https://github.com/acme/demo/releases/tag/{TAG}"),
        "assets_url": format!("{uri}/repos/acme/demo/releases/1/assets"),
        "upload_url": format!("{uri}/upload/repos/acme/demo/releases/1/assets{{?name,label}}"),
        "tarball_url": null,
        "zipball_url": null,
        "id": 1,
        "node_id": "R",
        "tag_name": TAG,
        "target_commitish": head,
        "name": TAG,
        "body": "notes",
        "draft": draft,
        "prerelease": false,
        "created_at": "2026-12-03T00:00:00Z",
        "published_at": null,
        "assets": []
    })
}

fn tag_ref(head: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "ref": format!("refs/tags/{TAG}"),
        "node_id": "R",
        "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{TAG}"),
        "object": {
            "type": "commit",
            "sha": head,
            "url": format!("https://api.github.com/repos/acme/demo/git/commits/{head}")
        }
    }))
}

async fn mount_empty_release(server: &MockServer, head: &str) {
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{TAG}")))
        .respond_with(not_found())
        .up_to_n_times(2)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{TAG}")))
        .respond_with(tag_ref(head))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(not_found())
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_payload(
            &uri,
            DraftState::Draft,
            head,
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_payload(
            &uri,
            DraftState::Draft,
            head,
        )))
        .mount(server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_payload(
            &uri,
            DraftState::Published,
            head,
        )))
        .mount(server)
        .await;
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn plant_repo(config_yaml: &str) -> (TempDir, String) {
    let root = TempDir::new().unwrap();
    common::write_config(root.path(), config_yaml);
    fs::create_dir_all(root.path().join("packages/alpha")).unwrap();
    fs::create_dir_all(root.path().join("packages/beta")).unwrap();
    fs::write(root.path().join("packages/alpha/VERSION"), "1.2.0\n").unwrap();
    fs::write(root.path().join("packages/beta/VERSION"), "1.2.0\n").unwrap();
    fs::write(
        root.path().join("packages/alpha/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## alpha 1.2.0

            - Alpha release.
        "},
    )
    .unwrap();
    fs::write(
        root.path().join("packages/beta/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## beta 1.2.0

            - Beta release.
        "},
    )
    .unwrap();
    common::init(root.path());
    let head = common::commit_all(root.path(), "release 1.2.0");
    common::git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/demo.git",
        ],
    );
    common::git(
        root.path(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    (root, head)
}

fn run_release(root: &Path, server: &MockServer, extra_args: &[&str]) -> Output {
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

#[test]
fn publish_before_and_after_run_in_order_with_resolved_packages_and_no_tokens() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let tools = TempDir::new().unwrap();
    let log = tools.path().join("events.log");
    let before_json = tools.path().join("before.json");
    let after_json = tools.path().join("after.json");
    let before = tools.path().join("before.sh");
    let after = tools.path().join("after.sh");
    let publisher = tools.path().join("pub.sh");

    write_exec(
        &before,
        &formatdoc! {r#"
            #!/bin/sh
            set -eu
            printf 'before:%s:%s:%s\n' "${{GITHUB_TOKEN:-}}" "${{VERCTL_REGISTRY_TOKEN:-}}" "${{VERCTL_OWNER_TOKEN:-}}" >> "{log}"
            printf '%s' "$VERCTL_PUBLISH_PACKAGES" > "{before_json}"
        "#, log = log.display(), before_json = before_json.display()},
    );
    write_exec(
        &after,
        &formatdoc! {r#"
            #!/bin/sh
            set -eu
            printf 'after:%s:%s:%s\n' "${{GITHUB_TOKEN:-}}" "${{VERCTL_REGISTRY_TOKEN:-}}" "${{VERCTL_OWNER_TOKEN:-}}" >> "{log}"
            printf '%s' "$VERCTL_PUBLISH_PACKAGES" > "{after_json}"
        "#, log = log.display(), after_json = after_json.display()},
    );
    write_exec(
        &publisher,
        &formatdoc! {r#"
            #!/bin/sh
            set -eu
            printf 'publish:%s\n' "$1" >> "{log}"
        "#, log = log.display()},
    );

    let (root, head) = plant_repo(&hook_config(&before, &after, &publisher));
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        mount_empty_release(&server, &head).await;
        server
    });

    let output = run_release(root.path(), &server, &[]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let lines: Vec<String> = fs::read_to_string(&log)
        .unwrap()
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
    let before_payload: Value =
        serde_json::from_str(&fs::read_to_string(&before_json).unwrap()).unwrap();
    let after_payload: Value =
        serde_json::from_str(&fs::read_to_string(&after_json).unwrap()).unwrap();
    assert_eq!(before_payload, expected);
    assert_eq!(after_payload, expected);
}

#[test]
fn publish_before_failure_stops_before_uploads_and_creates_no_release() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let tools = TempDir::new().unwrap();
    let log = tools.path().join("events.log");
    let before = tools.path().join("before.sh");
    let after = tools.path().join("after.sh");
    let publisher = tools.path().join("pub.sh");

    write_exec(
        &before,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'before\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    write_exec(
        &after,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'after\n' >> "{log}"
        "#, log = log.display()},
    );
    write_exec(
        &publisher,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'publish\n' >> "{log}"
        "#, log = log.display()},
    );

    let (root, head) = plant_repo(&hook_config(&before, &after, &publisher));
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        mount_empty_release(&server, &head).await;
        server
    });

    let output = run_release(root.path(), &server, &[]);
    assert!(!output.status.success(), "expected publish.before failure");
    assert_eq!(fs::read_to_string(&log).unwrap().trim(), "before");
    let requests = runtime.block_on(async { server.received_requests().await.unwrap() });
    assert!(
        !requests.iter().any(|req| req.method.as_str() == "POST"),
        "publish.before failure must create no draft Release"
    );
}

#[test]
fn publish_after_failure_leaves_draft_unpublished_without_tag() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let tools = TempDir::new().unwrap();
    let log = tools.path().join("events.log");
    let before = tools.path().join("before.sh");
    let after = tools.path().join("after.sh");
    let publisher = tools.path().join("pub.sh");

    write_exec(
        &before,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'before\n' >> "{log}"
        "#, log = log.display()},
    );
    write_exec(
        &after,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'after\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    write_exec(
        &publisher,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'publish\n' >> "{log}"
        "#, log = log.display()},
    );

    let (root, head) = plant_repo(&hook_config(&before, &after, &publisher));
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        mount_empty_release(&server, &head).await;
        server
    });

    let output = run_release(root.path(), &server, &[]);
    assert!(!output.status.success(), "expected publish.after failure");
    let requests = runtime.block_on(async { server.received_requests().await.unwrap() });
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

#[test]
fn dry_run_skips_publish_before_and_after_hooks() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let tools = TempDir::new().unwrap();
    let log = tools.path().join("events.log");
    let before = tools.path().join("before.sh");
    let after = tools.path().join("after.sh");
    let publisher = tools.path().join("pub.sh");

    write_exec(
        &before,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'before\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    write_exec(
        &after,
        &formatdoc! {r#"
            #!/bin/sh
            printf 'after\n' >> "{log}"
            exit 1
        "#, log = log.display()},
    );
    write_exec(
        &publisher,
        indoc! {"
            #!/bin/sh
            exit 1
        "},
    );

    let (root, head) = plant_repo(&hook_config(&before, &after, &publisher));
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        mount_empty_release(&server, &head).await;
        server
    });

    let output = run_release(root.path(), &server, &["--dry-run"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!log.exists(), "dry run must execute neither publish hook");
}

#[test]
fn config_validates_publish_hook_argv_and_rejects_unknown_keys() {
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

    let empty_before = Config::parse(indoc! {"
        publish:
          before: []
        packages:
          - name: demo
            path: VERSION
    "})
    .expect_err("empty publish.before");
    assert!(
        format!("{empty_before:#}").contains("publish.before"),
        "{empty_before:#}"
    );

    let blank_after = Config::parse(indoc! {r#"
        publish:
          after: [""]
        packages:
          - name: demo
            path: VERSION
    "#})
    .expect_err("blank publish.after");
    assert!(
        format!("{blank_after:#}").contains("publish.after"),
        "{blank_after:#}"
    );

    let unknown = Config::parse(indoc! {"
        publish:
          during: [echo]
        packages:
          - name: demo
            path: VERSION
    "})
    .expect_err("unknown publish hook key");
    assert!(format!("{unknown:#}").contains("during"), "{unknown:#}");
}
