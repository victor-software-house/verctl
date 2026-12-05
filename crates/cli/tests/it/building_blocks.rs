//! End-to-end integration tests for workspace publish dependency rules,
//! ecosystem lockfile guards, and Cargo/Bun cycle handling (`VER-096`).

use indoc::indoc;
use verctl::config::Config;
use verctl::publish;

use crate::common::{self, Suite, TestRepo};

#[test]
fn package_json_with_pnpm_lock_and_no_ecosystem_fails_status() {
    let suite = Suite::new("building-blocks-pnpm");
    let repo = TestRepo::init(suite.scenario("pnpm"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: web
                path: package.json
        "},
    );
    repo.file(
        "package.json",
        indoc! {r#"
            {
              "name": "web",
              "version": "1.0.0"
            }
        "#},
    )
    .file("pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
    repo.commit("init");

    let output = common::verctl()
        .current_dir(repo.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "expected non-bun lockfile refusal"
    );
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @r#"
    ver: package "web" at package.json has tracked pnpm-lock.yaml with no bun.lock
    and no ecosystem; declare an entry under ecosystems and set ecosystem on this
    package
    "#);
}

fn plant_cargo_workspace<'suite>(
    suite: &'suite Suite,
    name: &str,
    demo_toml: &str,
    xtask_toml: &str,
) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: crates/demo/Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/demo", "crates/xtask"]
            resolver = "3"
        "#},
    )
    .file("crates/demo/Cargo.toml", demo_toml)
    .file("crates/demo/src/lib.rs", "")
    .file("crates/xtask/Cargo.toml", xtask_toml)
    .file("crates/xtask/src/lib.rs", "");
    repo.commit("init");
    repo
}

#[test]
fn published_crate_depending_on_non_publishing_tool_crate_fails_status() {
    let suite = Suite::new("building-blocks-tool-dep");
    let repo = plant_cargo_workspace(
        &suite,
        "workspace",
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
        .current_dir(repo.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(!output.status.success(), "expected refusal");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @r#"
    ver: package "demo" publishes, so it cannot depend on workspace package "xtask",
    which does not publish
    "#);
}

#[test]
fn versioned_dev_dep_on_non_publishing_tool_crate_fails_status() {
    let suite = Suite::new("building-blocks-dev-dep");
    let repo = plant_cargo_workspace(
        &suite,
        "workspace",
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
        .current_dir(repo.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(!output.status.success(), "expected refusal");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @r#"
    ver: package "demo" publishes, so it cannot depend on workspace package "xtask",
    which does not publish
    "#);
}

#[test]
fn path_only_dev_dep_on_non_publishing_tool_crate_loads_cleanly() {
    let suite = Suite::new("building-blocks-path-only-dev");
    let repo = plant_cargo_workspace(
        &suite,
        "workspace",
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
        .current_dir(repo.path())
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
    let suite = Suite::new("building-blocks-cargo-cycle");
    let repo = TestRepo::init(suite.scenario("cycle"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: a
                path: crates/a/Cargo.toml
              - name: b
                path: crates/b/Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/a", "crates/b"]
            resolver = "3"
        "#},
    )
    .file(
        "crates/a/Cargo.toml",
        indoc! {r#"
            [package]
            name = "a"
            version = "0.1.0"
            edition = "2024"

            [dev-dependencies]
            b = { path = "../b", version = "0.1" }
        "#},
    )
    .file(
        "crates/b/Cargo.toml",
        indoc! {r#"
            [package]
            name = "b"
            version = "0.1.0"
            edition = "2024"

            [dev-dependencies]
            a = { path = "../a", version = "0.1" }
        "#},
    )
    .file("crates/a/src/lib.rs", "")
    .file("crates/b/src/lib.rs", "");
    repo.commit("init");

    let output = common::verctl()
        .current_dir(repo.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(!output.status.success(), "cargo cycle must be refused");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: cargo packages depend on each other in a cycle, which cargo cannot publish:
    a -> b -> a; a path-only development dependency breaks it
    ");
}

#[test]
fn bun_peer_cycle_keeps_listed_order_and_non_cyclic_orders_dependency_first() {
    let suite = Suite::new("building-blocks-bun-cycle");
    let repo = TestRepo::init(suite.scenario("bun"));
    let _ = common::write_config(
        repo.root(),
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
    repo.file("bun.lock", "{}\n");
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
        repo.file(format!("{dir}/package.json"), body);
    }
    repo.commit("init");

    let output = common::verctl()
        .current_dir(repo.path())
        .arg("status")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let config = Config::load(&repo.path().join(".config/ver.yaml")).unwrap();
    let planned = publish::plan(&config, repo.path()).unwrap();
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
    let suite = Suite::new("building-blocks-mise-dev-lock");
    let repo = TestRepo::init(suite.scenario("lock"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: VERSION
        "},
    );
    repo.file("VERSION", "1.0.0\n").file(
        "mise.dev.lock",
        indoc! {r#"
            lockfile_version = 2

            [[tools.rust]]
            version = "nightly-2026-11-01"

            [[tools.rust]]
            version = "1.100.0"
        "#},
    );
    repo.commit("init");

    let output = common::verctl()
        .current_dir(repo.path())
        .args(["check", "fragments", "served", "versions"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
