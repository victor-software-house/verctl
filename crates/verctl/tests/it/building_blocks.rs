//! End-to-end integration tests for workspace publish dependency rules,
//! ecosystem lockfile guards, and Cargo/Bun cycle handling (`VER-096`).

use std::fs;

use indoc::indoc;
use tempfile::TempDir;
use verctl::config::Config;
use verctl::publish;

use crate::common;

#[test]
fn package_json_with_pnpm_lock_and_no_ecosystem_fails_status() {
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: web
                path: package.json
        "},
    );
    fs::write(
        root.path().join("package.json"),
        indoc! {r#"
            {
              "name": "web",
              "version": "1.0.0"
            }
        "#},
    )
    .unwrap();
    fs::write(
        root.path().join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\n",
    )
    .unwrap();
    common::init(root.path());
    common::commit_all(root.path(), "init");

    let output = common::verctl()
        .current_dir(root.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "expected non-bun lockfile refusal"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("web"), "{stderr}");
    assert!(stderr.contains("ecosystems"), "{stderr}");
}

fn plant_cargo_workspace(demo_toml: &str, xtask_toml: &str) -> TempDir {
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: crates/demo/Cargo.toml
        "},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [workspace]
            members = ["crates/demo", "crates/xtask"]
            resolver = "3"
        "#},
    )
    .unwrap();
    fs::create_dir_all(root.path().join("crates/demo/src")).unwrap();
    fs::create_dir_all(root.path().join("crates/xtask/src")).unwrap();
    fs::write(root.path().join("crates/demo/Cargo.toml"), demo_toml).unwrap();
    fs::write(root.path().join("crates/demo/src/lib.rs"), "").unwrap();
    fs::write(root.path().join("crates/xtask/Cargo.toml"), xtask_toml).unwrap();
    fs::write(root.path().join("crates/xtask/src/lib.rs"), "").unwrap();
    common::init(root.path());
    common::commit_all(root.path(), "init");
    root
}

#[test]
fn published_crate_depending_on_non_publishing_tool_crate_fails_status() {
    let root = plant_cargo_workspace(
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
            edition = "2024"

            [dependencies]
            xtask = { path = "../xtask", version = "0.1.0" }
        "#},
        indoc! {r#"
            [package]
            name = "xtask"
            version = "0.1.0"
            edition = "2024"
            publish = false
        "#},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(!output.status.success(), "expected refusal");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("demo"), "{stderr}");
    assert!(stderr.contains("xtask"), "{stderr}");
}

#[test]
fn versioned_dev_dep_on_non_publishing_tool_crate_fails_status() {
    let root = plant_cargo_workspace(
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
            edition = "2024"

            [dev-dependencies]
            xtask = { path = "../xtask", version = "0.1" }
        "#},
        indoc! {r#"
            [package]
            name = "xtask"
            version = "0.1.0"
            edition = "2024"
            publish = false
        "#},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(!output.status.success(), "expected refusal");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("demo"), "{stderr}");
    assert!(stderr.contains("xtask"), "{stderr}");
}

#[test]
fn path_only_dev_dep_on_non_publishing_tool_crate_loads_cleanly() {
    let root = plant_cargo_workspace(
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
            edition = "2024"

            [dev-dependencies]
            xtask = { path = "../xtask" }
        "#},
        indoc! {r#"
            [package]
            name = "xtask"
            version = "0.1.0"
            edition = "2024"
            publish = false
        "#},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn cargo_versioned_dev_dep_cycle_fails_naming_cycle_and_remedy() {
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: a
                path: crates/a/Cargo.toml
              - name: b
                path: crates/b/Cargo.toml
        "},
    );
    fs::write(
        root.path().join("Cargo.toml"),
        indoc! {r#"
            [workspace]
            members = ["crates/a", "crates/b"]
            resolver = "3"
        "#},
    )
    .unwrap();
    fs::create_dir_all(root.path().join("crates/a/src")).unwrap();
    fs::create_dir_all(root.path().join("crates/b/src")).unwrap();
    fs::write(
        root.path().join("crates/a/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "a"
            version = "0.1.0"
            edition = "2024"

            [dev-dependencies]
            b = { path = "../b", version = "0.1" }
        "#},
    )
    .unwrap();
    fs::write(
        root.path().join("crates/b/Cargo.toml"),
        indoc! {r#"
            [package]
            name = "b"
            version = "0.1.0"
            edition = "2024"

            [dev-dependencies]
            a = { path = "../a", version = "0.1" }
        "#},
    )
    .unwrap();
    fs::write(root.path().join("crates/a/src/lib.rs"), "").unwrap();
    fs::write(root.path().join("crates/b/src/lib.rs"), "").unwrap();
    common::init(root.path());
    common::commit_all(root.path(), "init");

    let output = common::verctl()
        .current_dir(root.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(!output.status.success(), "cargo cycle must be refused");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("a -> b -> a"), "{stderr}");
    assert!(
        stderr.contains("path-only development dependency"),
        "{stderr}"
    );
}

#[test]
fn bun_peer_cycle_keeps_listed_order_and_non_cyclic_orders_dependency_first() {
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: '@demo/app'
                path: packages/app/package.json
              - name: '@demo/host'
                path: packages/host/package.json
              - name: '@demo/plugin'
                path: packages/plugin/package.json
              - name: '@demo/core'
                path: packages/core/package.json
        "},
    );
    fs::write(root.path().join("bun.lock"), "{}\n").unwrap();
    for (dir, body) in [
        (
            "packages/app",
            indoc! {r#"
                {
                  "name": "@demo/app",
                  "version": "1.0.0",
                  "dependencies": { "@demo/host": "^1.0.0" }
                }
            "#},
        ),
        (
            "packages/host",
            indoc! {r#"
                {
                  "name": "@demo/host",
                  "version": "1.0.0",
                  "dependencies": { "@demo/core": "^1.0.0" },
                  "peerDependencies": { "@demo/plugin": "^1.0.0" }
                }
            "#},
        ),
        (
            "packages/plugin",
            indoc! {r#"
                {
                  "name": "@demo/plugin",
                  "version": "1.0.0",
                  "peerDependencies": { "@demo/host": "^1.0.0" }
                }
            "#},
        ),
        (
            "packages/core",
            indoc! {r#"
                {
                  "name": "@demo/core",
                  "version": "1.0.0"
                }
            "#},
        ),
    ] {
        fs::create_dir_all(root.path().join(dir)).unwrap();
        fs::write(root.path().join(dir).join("package.json"), body).unwrap();
    }
    common::init(root.path());
    common::commit_all(root.path(), "init");

    let output = common::verctl()
        .current_dir(root.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let config = Config::load(&root.path().join(".config/ver.yaml")).unwrap();
    let planned = publish::plan(&config, root.path()).unwrap();
    let names: Vec<&str> = planned
        .packages
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["@demo/core", "@demo/host", "@demo/plugin", "@demo/app"]
    );
}

#[test]
fn reordered_mise_dev_lock_entries_pass_check() {
    let root = TempDir::new().unwrap();
    common::write_config(
        root.path(),
        indoc! {"
            packages:
              - name: demo
                path: VERSION
        "},
    );
    fs::write(root.path().join("VERSION"), "1.0.0\n").unwrap();
    fs::write(
        root.path().join("mise.dev.lock"),
        indoc! {r#"
            lockfile_version = 2

            [[tools.rust]]
            version = "nightly-2026-11-01"

            [[tools.rust]]
            version = "1.100.0"
        "#},
    )
    .unwrap();
    common::init(root.path());
    common::commit_all(root.path(), "init");

    let output = common::verctl()
        .current_dir(root.path())
        .args(["check", "fragments", "served", "versions"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
