//! Captures the 40-character release commit SHA at build time when Cargo runs
//! inside CI (`VERCTL_BUILD_SHA` or `GITHUB_SHA`), so `ver init` can pin
//! `.github/workflows/release.yml` to the exact immutable workflow ref of this
//! `ver` binary without any network lookup.

use std::env;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=VERCTL_BUILD_SHA");
    println!("cargo::rerun-if-env-changed=GITHUB_SHA");

    let sha = env::var("VERCTL_BUILD_SHA")
        .ok()
        .filter(|value| is_commit_sha(value))
        .or_else(|| {
            env::var("GITHUB_SHA")
                .ok()
                .filter(|value| is_commit_sha(value))
        })
        .unwrap_or_default();
    println!("cargo::rustc-env=VERCTL_BUILD_SHA={sha}");
}

fn is_commit_sha(raw: &str) -> bool {
    raw.len() == 40 && raw.bytes().all(|byte| byte.is_ascii_hexdigit())
}
