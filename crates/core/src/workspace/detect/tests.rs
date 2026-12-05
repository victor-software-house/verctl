use std::path::Path;

use verctl_test_support::{Root, Suite, git};

use super::follow_up;

/// `files` are workspace-relative; parents are created.
fn tree<'suite>(suite: &'suite Suite, name: &str, files: &[&str]) -> Root<'suite> {
    let root = suite.scenario(name);
    for rel in files {
        root.file(rel, "");
    }
    root
}

fn repo_at(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
}

#[test]
fn a_cargo_lock_beside_the_manifest_asks_for_the_narrowest_refresh() {
    let suite = Suite::new("workspace-detect");
    let root = tree(&suite, "cargo-beside", &["Cargo.toml", "Cargo.lock"]);
    assert_eq!(
        follow_up(&root.path().join("Cargo.toml")),
        Some("cargo update --workspace".into())
    );
}

#[test]
fn a_workspace_member_finds_the_lock_at_the_repository_root() {
    let suite = Suite::new("workspace-detect");
    let root = tree(
        &suite,
        "cargo-member",
        &["Cargo.lock", "crates/member/Cargo.toml"],
    );
    repo_at(root.path());
    assert_eq!(
        follow_up(&root.path().join("crates/member/Cargo.toml")),
        Some("cargo update --workspace".into())
    );
}

#[test]
fn a_workspace_member_runs_its_owner_beside_the_lock() {
    let suite = Suite::new("workspace-detect");
    let root = tree(
        &suite,
        "cargo-owner",
        &["Cargo.lock", "crates/member/Cargo.toml"],
    );
    repo_at(root.path());
    let owner = super::owner(&root.path().join("crates/member/Cargo.toml")).unwrap();
    let top = root.path().canonicalize().unwrap();
    assert_eq!(owner.dir, top);
    assert_eq!(owner.lockfile, Some(top.join("Cargo.lock")));
}

#[test]
fn a_cargo_lock_above_the_repository_is_not_ours() {
    let suite = Suite::new("workspace-detect");
    let root = tree(
        &suite,
        "cargo-above",
        &["Cargo.lock", "checkout/Cargo.toml"],
    );
    repo_at(&root.path().join("checkout"));
    assert_eq!(follow_up(&root.path().join("checkout/Cargo.toml")), None);
}

#[test]
fn without_a_repository_the_search_stays_in_the_directory() {
    let suite = Suite::new("workspace-detect");
    let root = tree(&suite, "no-repo", &["Cargo.lock", "member/Cargo.toml"]);
    assert_eq!(follow_up(&root.path().join("member/Cargo.toml")), None);
}

#[test]
fn a_bun_lock_at_the_repository_root_serves_a_package() {
    let suite = Suite::new("workspace-detect");
    let root = tree(
        &suite,
        "bun-root",
        &["bun.lock", "packages/pkg/package.json"],
    );
    repo_at(root.path());
    assert_eq!(
        follow_up(&root.path().join("packages/pkg/package.json")),
        Some("bun install".into())
    );
}

#[test]
fn a_bun_lock_above_the_repository_is_not_ours() {
    let suite = Suite::new("workspace-detect");
    let root = tree(&suite, "bun-above", &["bun.lock", "checkout/package.json"]);
    repo_at(&root.path().join("checkout"));
    assert_eq!(follow_up(&root.path().join("checkout/package.json")), None);
}

#[test]
fn a_uv_lock_at_the_repository_root_serves_a_python_package() {
    let suite = Suite::new("workspace-detect");
    let root = tree(&suite, "uv-root", &["uv.lock", "tools/cli/pyproject.toml"]);
    repo_at(root.path());
    assert_eq!(
        follow_up(&root.path().join("tools/cli/pyproject.toml")),
        Some("uv lock".into())
    );
}

#[test]
fn a_python_package_without_a_uv_lock_has_no_follow_up() {
    let suite = Suite::new("workspace-detect");
    let root = tree(&suite, "uv-none", &["pyproject.toml"]);
    assert_eq!(follow_up(&root.path().join("pyproject.toml")), None);
}

#[test]
fn the_package_manager_field_outranks_the_lockfile() {
    let suite = Suite::new("workspace-detect");
    let root = suite.scenario("package-manager");
    root.file("bun.lock", "");
    root.file("package.json", r#"{"packageManager":"pnpm@10.0.0"}"#);
    assert_eq!(
        follow_up(&root.path().join("package.json")),
        Some("pnpm install".into())
    );
}
