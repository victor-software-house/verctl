use std::fs;

use indoc::indoc;
use tempfile::TempDir;

use super::{Metadata, in_publish_order, is_virtual, members};

fn names(json: &str) -> Vec<String> {
    let metadata: Metadata = serde_json::from_str(json).unwrap();
    in_publish_order(&metadata)
        .unwrap()
        .into_iter()
        .map(|member| member.name)
        .collect()
}

#[test]
fn a_dependent_listed_first_publishes_after_its_dependency() {
    let found = names(indoc! {r#"
        {
          "workspace_root": "/w",
          "target_directory": "/w/target",
          "workspace_members": ["app", "core"],
          "packages": [
            {"id": "app", "name": "app", "version": "0.0.2", "manifest_path": "/w/app/Cargo.toml", "publish": null,
             "dependencies": [{"name": "core", "req": "=0.0.2", "kind": null}]},
            {"id": "core", "name": "core", "version": "0.0.2", "manifest_path": "/w/core/Cargo.toml", "publish": null,
             "dependencies": []}
          ]
        }
    "#});
    assert_eq!(found, ["core", "app"]);
}

#[test]
fn a_path_only_dev_dependency_does_not_order_publishes() {
    let found = names(indoc! {r#"
        {
          "workspace_root": "/w",
          "target_directory": "/w/target",
          "workspace_members": ["core", "app"],
          "packages": [
            {"id": "core", "name": "core", "version": "0.0.2", "manifest_path": "/w/core/Cargo.toml", "publish": null,
             "dependencies": [{"name": "app", "req": "*", "kind": "dev"}]},
            {"id": "app", "name": "app", "version": "0.0.2", "manifest_path": "/w/app/Cargo.toml", "publish": null,
             "dependencies": [{"name": "core", "req": "=0.0.2", "kind": null}]}
          ]
        }
    "#});
    assert_eq!(found, ["core", "app"]);
}

#[test]
fn a_member_with_publish_false_is_left_out() {
    let found = names(indoc! {r#"
        {
          "workspace_root": "/w",
          "target_directory": "/w/target",
          "workspace_members": ["core", "xtask"],
          "packages": [
            {"id": "core", "name": "core", "version": "0.0.2", "manifest_path": "/w/core/Cargo.toml", "publish": ["crates-io"],
             "dependencies": []},
            {"id": "xtask", "name": "xtask", "version": "0.1.0", "manifest_path": "/w/xtask/Cargo.toml", "publish": [],
             "dependencies": [{"name": "core", "req": "*", "kind": null}]}
          ]
        }
    "#});
    assert_eq!(found, ["core"]);
}

#[test]
fn versioned_dev_dependencies_both_ways_are_a_cycle() {
    let metadata: Metadata = serde_json::from_str(indoc! {r#"
        {
          "workspace_root": "/w",
          "target_directory": "/w/target",
          "workspace_members": ["a", "b"],
          "packages": [
            {"id": "a", "name": "a", "version": "0.1.0", "manifest_path": "/w/a/Cargo.toml", "publish": null,
             "dependencies": [{"name": "b", "req": "^0.1", "kind": "dev"}]},
            {"id": "b", "name": "b", "version": "0.1.0", "manifest_path": "/w/b/Cargo.toml", "publish": null,
             "dependencies": [{"name": "a", "req": "^0.1", "kind": "dev"}]}
          ]
        }
    "#})
    .unwrap();
    let error = in_publish_order(&metadata).unwrap_err();
    assert!(format!("{error:#}").contains("a -> b -> a"), "{error:#}");
}

/// The real `cargo metadata` resolves member globs, inherited versions,
/// and `publish = false`.
#[test]
fn cargo_metadata_lists_the_publishing_members() {
    let root = TempDir::new().unwrap();
    let write = |path: &str, body: &str| {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    };
    write(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["crates/*"]

            [workspace.package]
            version = "0.0.2"
            edition = "2024"
        "#},
    );
    write(
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-app"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            demo-core = { version = "=0.0.2", path = "../core" }
        "#},
    );
    write("crates/app/src/lib.rs", "");
    write(
        "crates/core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-core"
            version.workspace = true
            edition.workspace = true
        "#},
    );
    write("crates/core/src/lib.rs", "");
    write(
        "crates/xtask/Cargo.toml",
        indoc! {r#"
            [package]
            name = "xtask"
            version = "0.1.0"
            edition.workspace = true
            publish = false
        "#},
    );
    write("crates/xtask/src/main.rs", "fn main() {}");
    let manifest = root.path().join("Cargo.toml");
    assert!(is_virtual(&manifest).unwrap());
    assert!(!is_virtual(&root.path().join("crates/app/Cargo.toml")).unwrap());
    let found = members(&manifest).unwrap();
    let shown: Vec<(&str, &str)> = found
        .iter()
        .map(|member| (member.name.as_str(), member.version.as_str()))
        .collect();
    assert_eq!(shown, [("demo-core", "0.0.2"), ("demo-app", "0.0.2")]);
    assert_eq!(found[0].workspace_deps, Vec::<String>::new());
    assert_eq!(found[1].workspace_deps, ["demo-core"]);

    let ws = super::workspace_metadata(&manifest).unwrap();
    assert_eq!(ws.packages.len(), 3);
    let core = ws
        .packages
        .iter()
        .find(|pkg| pkg.name == "demo-core")
        .unwrap();
    assert_eq!(core.version, "0.0.2");
    assert!(core.targets.iter().any(|target| target.kind == ["lib"]));
}

#[test]
fn parse_workspace_metadata_rejects_missing_or_empty_paths() {
    let missing = super::parse_workspace_metadata(indoc! {r#"
        {"workspace_root": "/w", "workspace_members": [], "packages": []}
    "#})
    .unwrap_err();
    assert!(
        format!("{missing:#}").contains("target_directory"),
        "{missing:#}"
    );

    let empty = super::parse_workspace_metadata(indoc! {r#"
        {"workspace_root": "", "target_directory": "/w/target", "workspace_members": [], "packages": []}
    "#})
    .unwrap_err();
    assert!(format!("{empty:#}").contains("workspace_root"), "{empty:#}");
}

#[test]
fn explicit_zero_version_explicit_member_escaped_root_and_ownership_match_cargo() {
    let outer = TempDir::new().unwrap();
    let root = outer.path().join("proj[1]");
    let write = |rel: &str, body: &str| {
        let full = root.join(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, body).unwrap();
    };
    write(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["crates/explicit", "glob/*"]
            exclude = ["crates"]
        "#},
    );
    write(
        "crates/explicit/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-explicit"
            version = "0.0.0"
            edition = "2024"
        "#},
    );
    write("crates/explicit/src/lib.rs", "");
    write(
        "glob/found/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-glob"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    write("glob/found/src/lib.rs", "");
    write(
        "orphan/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-orphan"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    write("orphan/src/lib.rs", "");

    let found = members(&root.join("Cargo.toml")).unwrap();
    let names: Vec<&str> = found.iter().map(|member| member.name.as_str()).collect();
    assert_eq!(names, ["demo-explicit", "demo-glob"]);

    let orphan_err = members(&root.join("orphan/Cargo.toml")).unwrap_err();
    assert!(
        format!("{orphan_err:#}").contains("does not include it"),
        "{orphan_err:#}"
    );
}
