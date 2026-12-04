//! End-to-end integration tests for declarative steps, lifecycle attachment
//! points (`version`, `verify`, `released`), per-package publish overrides,
//! and lockfile step verification (`VER-096`).

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Output;
use std::{env, fs};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use tempfile::TempDir;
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

fn write_fragment(root: &Path, name: &str, packages: &str, summary: &str) {
    let dir = root.join(".changeset");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{name}.md")),
        formatdoc! {"
            ---
            {packages}
            ---

            {summary}
        "},
    )
    .unwrap();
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
        .env("GITHUB_API_URL", server.uri())
        .arg("release")
        .args(extra_args)
        .output()
        .unwrap()
}

fn plant_version_repo(config_yaml: &str) -> TempDir {
    let root = TempDir::new().unwrap();
    common::write_config(root.path(), config_yaml);
    fs::write(root.path().join("VERSION"), "1.0.0\n").unwrap();
    fs::write(root.path().join("README.md"), "# demo\n").unwrap();
    fs::create_dir_all(root.path().join("src")).unwrap();
    fs::write(
        root.path().join("src/version.rs"),
        indoc! {r#"
            pub const VERSION: &str = "1.0.0";
        "#},
    )
    .unwrap();
    write_fragment(root.path(), "bump", "demo: minor", "Add step support.");
    common::init(root.path());
    common::commit_all(root.path(), "init");
    root
}

fn plant_release_repo(config_yaml: &str) -> (TempDir, String) {
    let root = TempDir::new().unwrap();
    common::write_config(root.path(), config_yaml);
    fs::write(root.path().join("VERSION"), "1.2.0\n").unwrap();
    fs::write(
        root.path().join("CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 1.2.0

            - Demo release.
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

#[test]
fn version_step_writing_undeclared_file_fails_naming_file_and_step() {
    let tools = TempDir::new().unwrap();
    let script = tools.path().join("write-version.sh");
    write_exec(
        &script,
        indoc! {r#"
            #!/bin/sh
            set -eu
            printf 'pub const VERSION: &str = "%s";\n' "$VERCTL_VERSION" > src/version.rs
            echo 'unexpected' >> README.md
        "#},
    );
    let config = formatdoc! {r#"
        steps:
          version-file:
            run: ["{script}"]
            writes: [src/version.rs]
        packages:
          - name: demo
            path: VERSION
            at:
              version: [version-file]
    "#, script = script.display()};
    let root = plant_version_repo(&config);

    let output = common::verctl()
        .current_dir(root.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(!output.status.success(), "undeclared write must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("README.md"), "{stderr}");
    assert!(stderr.contains("version-file"), "{stderr}");
}

#[test]
fn version_step_writing_only_declared_writes_succeeds() {
    let tools = TempDir::new().unwrap();
    let script = tools.path().join("write-version.sh");
    write_exec(
        &script,
        indoc! {r#"
            #!/bin/sh
            set -eu
            test -f "$VERCTL_PLAN"
            printf 'pub const VERSION: &str = "%s";\n' "$VERCTL_VERSION" > src/version.rs
        "#},
    );
    let config = formatdoc! {r#"
        steps:
          version-file:
            run: ["{script}"]
            writes: [src/version.rs]
        packages:
          - name: demo
            path: VERSION
            at:
              version: [version-file]
    "#, script = script.display()};
    let root = plant_version_repo(&config);

    let output = common::verctl()
        .current_dir(root.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.path().join("src/version.rs")).unwrap(),
        indoc! {r#"
            pub const VERSION: &str = "1.1.0";
        "#}
    );
}

#[test]
fn stale_lockfile_after_declared_ecosystem_step_fails_naming_lockfile() {
    let tools = TempDir::new().unwrap();
    let noop = tools.path().join("noop-uv-lock.sh");
    write_exec(
        &noop,
        indoc! {"
            #!/bin/sh
            exit 0
        "},
    );
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        &formatdoc! {r#"
            steps:
              uv-lock:
                run: ["{noop}"]
                writes: [uv.lock]
            ecosystems:
              uv-python:
                lockfile: uv-lock
            packages:
              - name: pytool
                path: pyproject.toml
                ecosystem: uv-python
                publisher: none
        "#, noop = noop.display()},
    );
    fs::write(
        root.path().join("pyproject.toml"),
        indoc! {r#"
            [project]
            name = "pytool"
            version = "1.0.0"
        "#},
    )
    .unwrap();
    fs::write(
        root.path().join("uv.lock"),
        indoc! {r#"
            version = 1

            [[package]]
            name = "pytool"
            version = "1.0.0"
            source = { virtual = "." }
        "#},
    )
    .unwrap();
    write_fragment(root.path(), "bump", "pytool: minor", "Bump python tool.");
    common::init(root.path());
    common::commit_all(root.path(), "init");

    let output = common::verctl()
        .current_dir(root.path())
        .arg("version")
        .output()
        .unwrap();
    assert!(!output.status.success(), "stale uv.lock must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("uv.lock"), "{stderr}");
}

#[tokio::test]
async fn verify_step_failure_stops_release_before_any_side_effect() {
    let tools = TempDir::new().unwrap();
    let smoke = tools.path().join("smoke.sh");
    let pub_log = tools.path().join("pub.log");
    let publisher = tools.path().join("pub.sh");
    write_exec(
        &smoke,
        indoc! {"
            #!/bin/sh
            exit 1
        "},
    );
    write_exec(
        &publisher,
        &formatdoc! {r#"
            #!/bin/sh
            echo ran >> "{log}"
        "#, log = pub_log.display()},
    );
    let config = formatdoc! {r#"
        release_checks: []
        steps:
          smoke:
            run: ["{smoke}"]
          pub-step:
            run: ["{publisher}"]
        at:
          verify: [smoke]
        packages:
          - name: demo
            path: VERSION
            publish: pub-step
    "#, smoke = smoke.display(), publisher = publisher.display()};
    let (root, head) = plant_release_repo(&config);
    let server = MockServer::start().await;
    mount_empty_release(&server, &head).await;

    let output = run_release(root.path(), &server, &[]);
    assert!(!output.status.success(), "failing verify step must abort");
    assert!(
        !pub_log.exists(),
        "publisher must not run after verify fails"
    );
    let requests = server.received_requests().await.unwrap();
    assert!(
        !requests.iter().any(|req| req.method.as_str() == "POST"),
        "verify failure must create no draft Release"
    );
}

#[tokio::test]
async fn released_step_whose_check_exits_zero_reports_already_and_skips() {
    let tools = TempDir::new().unwrap();
    let marker = tools.path().join("announced");
    let announce = tools.path().join("announce.sh");
    let check = tools.path().join("check.sh");
    write_exec(
        &announce,
        &formatdoc! {r#"
            #!/bin/sh
            echo ran > "{marker}"
        "#, marker = marker.display()},
    );
    write_exec(
        &check,
        indoc! {"
            #!/bin/sh
            exit 0
        "},
    );
    let config = formatdoc! {r#"
        release_checks: []
        steps:
          announce:
            run: ["{announce}"]
            check: ["{check}"]
        at:
          released: [announce]
        packages:
          - name: demo
            path: VERSION
            publisher: none
    "#, announce = announce.display(), check = check.display()};
    let (root, head) = plant_release_repo(&config);
    let server = MockServer::start().await;
    mount_empty_release(&server, &head).await;

    let output = run_release(root.path(), &server, &[]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("announce: already"), "{stdout}");
    assert!(!marker.exists(), "announce must not run when check exits 0");
}

#[tokio::test]
async fn cargo_package_publish_step_runs_step_and_queries_crates_io() {
    let tools = TempDir::new().unwrap();
    let env_dump = tools.path().join("env.txt");
    let step_pub = tools.path().join("demo-publish.sh");
    write_exec(
        &step_pub,
        &formatdoc! {r#"
            #!/bin/sh
            set -eu
            test -f "$VERCTL_PLAN"
            printf '%s|%s|%s|%s\n' \
              "$VERCTL_PACKAGE" "$VERCTL_VERSION" "$VERCTL_TAG" "$VERCTL_RELEASE_COMMIT" > "{dump}"
        "#, dump = env_dump.display()},
    );
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        &formatdoc! {r#"
            release_checks: []
            steps:
              demo-publish:
                run: ["{step_pub}"]
            packages:
              - name: demo
                path: Cargo.toml
                publish: demo-publish
        "#, step_pub = step_pub.display()},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.2.0"
            edition = "2024"
        "#},
    )
    .unwrap();
    fs::write(
        root.path().join("CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 1.2.0

            - Release demo.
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

    let github = MockServer::start().await;
    mount_empty_release(&github, &head).await;

    let index = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/de/mo/demo"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(2)
        .mount(&index)
        .await;
    Mock::given(method("GET"))
        .and(path("/de/mo/demo"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"{"name":"demo","vers":"1.2.0","yanked":false}"#),
        )
        .mount(&index)
        .await;

    let output = run_release(root.path(), &github, &["--crates-io-index", &index.uri()]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(&env_dump).unwrap(),
        format!("demo|1.2.0|{TAG}|{head}\n")
    );
    let index_hits = index.received_requests().await.unwrap();
    assert!(
        index_hits.len() >= 3,
        "expected sparse-index check before and after step publish: {index_hits:?}"
    );
}

#[tokio::test]
async fn released_step_reports_already_on_rerun_when_release_already_complete() {
    let tools = TempDir::new().unwrap();
    let marker = tools.path().join("announced");
    let announce = tools.path().join("announce.sh");
    let check = tools.path().join("check.sh");
    write_exec(
        &announce,
        &formatdoc! {r#"
            #!/bin/sh
            echo ran > "{marker}"
        "#, marker = marker.display()},
    );
    write_exec(
        &check,
        indoc! {"
            #!/bin/sh
            exit 0
        "},
    );
    let config = formatdoc! {r#"
        release_checks: []
        steps:
          announce:
            run: ["{announce}"]
            check: ["{check}"]
        at:
          released: [announce]
        packages:
          - name: demo
            path: VERSION
            publisher: none
    "#, announce = announce.display(), check = check.display()};
    let (root, head) = plant_release_repo(&config);
    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{TAG}")))
        .respond_with(tag_ref(&head))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_payload(
            &uri,
            DraftState::Published,
            &head,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([release_payload(
                &uri,
                DraftState::Published,
                &head
            )])),
        )
        .mount(&server)
        .await;

    let output = run_release(root.path(), &server, &[]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("announce: already"), "{stdout}");
    assert!(!marker.exists(), "announce must not run when check exits 0");
}
