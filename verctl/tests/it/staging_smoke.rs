//! Live end-to-end smoke test against `https://staging.crates.io/api/v1` and
//! `https://index.staging.crates.io`.
//!
//! Marked `#[ignore]` so PR CI remains 100% offline. Run via
//! `mise run staging:smoke` or `.github/workflows/staging-smoke.yml` with
//! `STAGING_CRATES_IO_TOKEN` set to a token minted on staging.crates.io.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use indoc::formatdoc;
use tempfile::TempDir;
use verctl::registry::publish::{PublishOutcome, crates_io_publish, read_new_crate};
use verctl::registry::{
    Check, CreateOutcome, LISTING_DELAYS, PublishAccess, TrustpubOnlyOutcome,
    crates_io_add_github_config, crates_io_delete_github_configs_for_workflow,
    crates_io_github_configs, crates_io_set_trustpub_only, crates_io_trustpub_only,
    crates_io_user_owners, wait_listed,
};
use verctl_core::repo::Repo;

const STAGING_API: &str = "https://staging.crates.io/api/v1";
const STAGING_INDEX: &str = "https://index.staging.crates.io";
const SMOKE_CRATE: &str = "verctl-staging-smoke";

fn write_smoke_crate(root: &Path, version: &str) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "pub fn smoke() -> u8 { 1 }\n").unwrap();
    fs::write(
        root.join("README.md"),
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
        "# verctl-staging-smoke\n\nAutomated staging smoke fixture.\n",
    )
    .unwrap();
    fs::write(
        root.join("Cargo.toml"),
        formatdoc! {r#"
            [package]
            name = "{SMOKE_CRATE}"
            version = "{version}"
            edition = "2024"
            license = "MIT"
            description = "Automated staging smoke check for verctl direct crates.io publishing"
            repository = "https://github.com/victor-software-house/verctl"
            readme = "README.md"
        "#},
    )
    .unwrap();
}

struct SmokeGuard<'a> {
    token: &'a str,
    repo: &'a Repo,
}

impl Drop for SmokeGuard<'_> {
    fn drop(&mut self) {
        let _ = crates_io_set_trustpub_only(
            STAGING_API,
            SMOKE_CRATE,
            self.token,
            PublishAccess::AllowTokens,
        );
        let _ = crates_io_delete_github_configs_for_workflow(
            STAGING_API,
            SMOKE_CRATE,
            self.token,
            self.repo,
            "staging-smoke.yml",
        );
    }
}

fn verify_staging_trustpub_roundtrip(token: &str, repo: &Repo) {
    let _guard = SmokeGuard { token, repo };
    let _ = crates_io_delete_github_configs_for_workflow(
        STAGING_API,
        SMOKE_CRATE,
        token,
        repo,
        "staging-smoke.yml",
    )
    .unwrap();
    let added =
        crates_io_add_github_config(STAGING_API, SMOKE_CRATE, token, repo, "staging-smoke.yml")
            .unwrap();
    assert!(
        matches!(added, CreateOutcome::Created),
        "staging.crates.io did not create the trusted publisher config: {added:?}"
    );
    let listed = crates_io_github_configs(STAGING_API, SMOKE_CRATE, token).unwrap();
    assert!(
        format!("{listed:?}").contains("staging-smoke.yml"),
        "expected staging-smoke.yml in staging trusted publisher configs: {listed:?}"
    );
    let enforced =
        crates_io_set_trustpub_only(STAGING_API, SMOKE_CRATE, token, PublishAccess::TrustedOnly)
            .unwrap();
    assert!(
        matches!(enforced, TrustpubOnlyOutcome::Updated),
        "staging.crates.io did not enable trustpub_only: {enforced:?}"
    );
    assert_eq!(
        crates_io_trustpub_only(STAGING_API, SMOKE_CRATE).unwrap(),
        Some(PublishAccess::TrustedOnly),
        "expected trustpub_only=true after PATCH on staging.crates.io"
    );
    let restored =
        crates_io_set_trustpub_only(STAGING_API, SMOKE_CRATE, token, PublishAccess::AllowTokens)
            .unwrap();
    assert!(
        matches!(restored, TrustpubOnlyOutcome::Updated),
        "staging.crates.io did not reset trustpub_only for future smoke runs: {restored:?}"
    );
    assert_eq!(
        crates_io_trustpub_only(STAGING_API, SMOKE_CRATE).unwrap(),
        Some(PublishAccess::AllowTokens),
        "expected trustpub_only=false after reset on staging.crates.io"
    );
    let removed = crates_io_delete_github_configs_for_workflow(
        STAGING_API,
        SMOKE_CRATE,
        token,
        repo,
        "staging-smoke.yml",
    )
    .unwrap();
    assert_eq!(removed, 1, "expected cleanup to remove the smoke entry");
}

#[test]
#[ignore = "contacts live https://staging.crates.io; run via mise run staging:smoke"]
fn live_staging_crates_io_publish_index_and_trust_smoke() {
    let token = env::var("STAGING_CRATES_IO_TOKEN")
        .expect("STAGING_CRATES_IO_TOKEN must be set to run the staging.crates.io smoke test");
    let run_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let version = format!("0.0.1-smoke.{run_id}");

    let dir = TempDir::new().unwrap();
    write_smoke_crate(dir.path(), &version);

    let reset =
        crates_io_set_trustpub_only(STAGING_API, SMOKE_CRATE, &token, PublishAccess::AllowTokens)
            .unwrap();
    assert!(
        matches!(reset, TrustpubOnlyOutcome::Updated),
        "staging.crates.io refused pre-publish AllowTokens reset: {reset:?}"
    );

    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let packed = Command::new(&cargo)
        .current_dir(dir.path())
        .args(["package", "--no-verify", "--allow-dirty"])
        .output()
        .unwrap();
    assert!(
        packed.status.success(),
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
        "cargo package failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&packed.stdout),
        String::from_utf8_lossy(&packed.stderr)
    );

    let tarball = dir
        .path()
        .join(format!("target/package/{SMOKE_CRATE}-{version}.crate"));
    let metadata = read_new_crate(&tarball, SMOKE_CRATE, &version).unwrap();
    let outcome = crates_io_publish(STAGING_API, &token, &metadata, &tarball).unwrap();
    match outcome {
        PublishOutcome::Published { warnings: _ } | PublishOutcome::AlreadyPublished => {}
        PublishOutcome::RateLimited {
            retry_after,
            retry_at: _,
            detail,
        } => {
            panic!("staging.crates.io rate limited smoke publish ({retry_after:?}): {detail:?}");
        }
    }

    let check = Check::CratesIo {
        name: SMOKE_CRATE.to_owned(),
    };
    let coord = format!("{SMOKE_CRATE}@{version}");
    wait_listed(
        &check,
        STAGING_INDEX,
        &coord,
        &version,
        &[],
        &LISTING_DELAYS,
    )
    .unwrap();

    let owners = crates_io_user_owners(STAGING_API, SMOKE_CRATE).unwrap();
    assert!(
        owners.as_ref().is_some_and(|list| !list.is_empty()),
        "expected owners on staging.crates.io for {SMOKE_CRATE}, got {owners:?}"
    );

    let repo = Repo {
        owner: "victor-software-house".to_owned(),
        name: "verctl".to_owned(),
    };
    verify_staging_trustpub_roundtrip(&token, &repo);
}
