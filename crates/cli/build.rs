//! Captures the 40-character release commit SHA at build time.
//!
//! Accepts `VERCTL_BUILD_SHA`, or `GITHUB_SHA` during verctl's own release
//! builds on `main` or tags, so `ver init` can pin `release.yml` offline.

use std::env;

const VERCTL_REPO: &str = "victor-software-house/verctl";

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=VERCTL_BUILD_SHA");
    println!("cargo::rerun-if-env-changed=GITHUB_SHA");
    println!("cargo::rerun-if-env-changed=GITHUB_REPOSITORY");
    println!("cargo::rerun-if-env-changed=GITHUB_REF");
    println!("cargo::rerun-if-env-changed=GITHUB_EVENT_NAME");

    let sha = env::var("VERCTL_BUILD_SHA")
        .ok()
        .filter(|value| is_commit_sha(value))
        .or_else(verctl_release_github_sha)
        .unwrap_or_default();
    println!("cargo::rustc-env=VERCTL_BUILD_SHA={sha}");
}

fn verctl_release_github_sha() -> Option<String> {
    let is_verctl_repo = env::var("GITHUB_REPOSITORY").ok().as_deref() == Some(VERCTL_REPO);
    let is_release_event = matches!(
        env::var("GITHUB_EVENT_NAME").ok().as_deref(),
        Some("push" | "workflow_dispatch")
    );
    let is_release_ref = env::var("GITHUB_REF")
        .ok()
        .is_some_and(|git_ref| git_ref == "refs/heads/main" || git_ref.starts_with("refs/tags/"));
    if !(is_verctl_repo && is_release_event && is_release_ref) {
        return None;
    }
    env::var("GITHUB_SHA")
        .ok()
        .filter(|value| is_commit_sha(value))
}

fn is_commit_sha(raw: &str) -> bool {
    raw.len() == 40 && raw.bytes().all(|byte| byte.is_ascii_hexdigit())
}
