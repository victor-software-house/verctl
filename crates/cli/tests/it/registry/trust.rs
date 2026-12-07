use indoc::indoc;
use serde_json::Value;
use tokio::task;
use verctl::config::Config;
use verctl::registry_check::{State, TrustpubOnly};
use verctl::registry_token::OWNER;
use verctl::trust_check;
use wiremock::MockServer;

use super::{crates_of, entries, newest, owned_by, refused, registry, repository, trust};
use crate::common;
use crate::common::Suite;
use crate::common::mocks::allow_token_publishes;

/// A missing entry: an owner's token reads the entries, and none names the
/// default workflow file `release.yml`, so the failure names the crate and
/// that file. An entry that names it passes.
#[tokio::test]
async fn trust_with_a_missing_entry() {
    let suite = Suite::new("registry-trust-missing");
    let repo = repository(
        &suite,
        "trust",
        "owners: [any-victor]",
        &["demo", "demo-core"],
        &[],
    );
    let config = Config::load(&repo.path().join(common::TEST_CONFIG_FILE)).unwrap();
    assert_eq!(config.release_workflow, "release.yml");
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    owned_by(&server, "demo-core", &["any-victor"]).await;
    entries(&server, "demo", &["self-release.yml"]).await;
    entries(&server, "demo-core", &["release.yml"]).await;
    let report = trust(&server, crates_of(repo.path()), &config.release_workflow).await;
    let trust_check::Report::Set {
        crates,
        repository: _,
        workflow: _,
    } = &report
    else {
        panic!("{report:?}");
    };
    assert!(
        matches!(&crates[0].state, trust_check::State::Untrusted { entries } if entries.len() == 1),
        "{crates:?}"
    );
    assert_eq!(crates[1].state, trust_check::State::Trusted);
    assert_eq!(
        report.failures(),
        [
            "demo: lacks a trusted publisher for release.yml in acme/demo; add one on crates.io that names this repository and workflow file"
        ]
    );
}

/// A crate whose entries crates.io refuses to the token fails alone: the run
/// returns a report, the next crate is still read and passes, and the failure
/// names only the refused crate and crates.io's reason.
#[tokio::test]
async fn trust_with_a_refused_crate_still_checks_the_next() {
    let suite = Suite::new("registry-trust-refused");
    let repo = repository(
        &suite,
        "refused",
        "owners: [any-victor]",
        &["demo", "demo-core"],
        &[],
    );
    let config = Config::load(&repo.path().join(common::TEST_CONFIG_FILE)).unwrap();
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    owned_by(&server, "demo-core", &["any-victor"]).await;
    refused(&server, "demo").await;
    entries(&server, "demo-core", &["release.yml"]).await;
    let report = trust(&server, crates_of(repo.path()), &config.release_workflow).await;
    let trust_check::Report::Set {
        crates,
        repository: _,
        workflow: _,
    } = &report
    else {
        panic!("{report:?}");
    };
    assert_eq!(
        crates[0].state,
        trust_check::State::Refused {
            detail: "You are not an owner of this crate".into()
        }
    );
    assert_eq!(crates[1].state, trust_check::State::Trusted);
    assert_eq!(
        report.failures(),
        [
            "demo: crates.io refused to list its trusted publishers (You are not an owner of this crate); the token's user must be an owner of the crate"
        ]
    );
}

/// A caller of another name: with `release_workflow: self-release.yml`, the
/// entry naming that file passes.
#[tokio::test]
async fn trust_looks_for_the_release_workflow() {
    let suite = Suite::new("registry-trust-workflow");
    let repo = repository(
        &suite,
        "workflow",
        "release_workflow: self-release.yml",
        &["demo"],
        &[],
    );
    let config = Config::load(&repo.path().join(common::TEST_CONFIG_FILE)).unwrap();
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    entries(&server, "demo", &["self-release.yml"]).await;
    let report = trust(&server, crates_of(repo.path()), &config.release_workflow).await;
    assert_eq!(report.failures(), Vec::<String>::new());
}

/// No token: `trust` fails naming `VERCTL_OWNER_TOKEN`, and sends no
/// request to `/api/v1/trusted_publishing/github_configs`, or anywhere.
#[tokio::test]
async fn trust_with_no_token_sends_no_request() {
    let suite = Suite::new("registry-trust-no-token");
    let repo = repository(&suite, "no-token", "owners: [any-victor]", &["demo"], &[]);
    let config = Config::load(&repo.path().join(common::TEST_CONFIG_FILE)).unwrap();
    let server = MockServer::start().await;
    entries(&server, "demo", &["release.yml"]).await;
    let api = server.uri();
    let root = repo.path().to_path_buf();
    let report = task::spawn_blocking(move || trust_check::check(&config, &root, &api, None))
        .await
        .expect("join blocking trust check")
        .expect("trust_check::check result");
    assert_eq!(report, trust_check::Report::Unset { variable: OWNER });
    let failures = report.failures();
    assert_eq!(failures.len(), 1);
    assert!(
        failures[0].starts_with("VERCTL_OWNER_TOKEN is unset"),
        "{failures:?}"
    );
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() != "/trusted_publishing/github_configs"),
        "{requests:?}"
    );
    assert!(requests.is_empty(), "{requests:?}");
}

/// `check registry` fails when crates.io reports `trustpub_only: false` while
/// `.ctl/ver.yaml` requires trusted publishing only (the default).
#[tokio::test]
async fn registry_fails_when_trustpub_only_is_disabled() {
    let suite = Suite::new("registry-trustpub-disabled");
    let repo = repository(&suite, "disabled", "owners: [any-victor]", &["demo"], &[]);
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    allow_token_publishes(&server, "demo").await;
    newest(&server, "demo", Value::Null).await;
    let report = registry(&server, crates_of(repo.path())).await;
    let failures = report.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    insta::assert_snapshot!(failures[0], @"demo: accepts API-token publishes on crates.io (`trustpub_only` is false); run `verctl release trust demo` to require trusted publishing only, or set `trusted_publishing_only = false` in .config/ver.toml");
    assert!(
        matches!(
            &report.crates[0].state,
            State::Present {
                trustpub_only: TrustpubOnly::Unprotected,
                owners: _,
                expected: _,
                lacking: _,
                trusted: _,
            }
        ),
        "{:?}",
        report.crates[0]
    );
}

/// `trusted_publishing_only: false` (top-level or per-package) allows a crate
/// with `trustpub_only: false` on crates.io to pass both `check registry` and
/// `check trust`.
#[tokio::test]
async fn trusted_publishing_only_false_allows_token_publishes() {
    let suite = Suite::new("registry-trustpub-false");
    let repo = repository(
        &suite,
        "allowed",
        indoc! {"
            owners: [any-victor]
            trusted_publishing_only: false
        "},
        &["demo"],
        &[],
    );
    let config = Config::load(&repo.path().join(common::TEST_CONFIG_FILE)).unwrap();
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    allow_token_publishes(&server, "demo").await;
    newest(&server, "demo", Value::Null).await;
    entries(&server, "demo", &["release.yml"]).await;

    let reg = registry(&server, crates_of(repo.path())).await;
    assert_eq!(reg.failures(), Vec::<String>::new());
    assert!(matches!(
        &reg.crates[0].state,
        State::Present {
            trustpub_only: TrustpubOnly::Allowed,
            owners: _,
            expected: _,
            lacking: _,
            trusted: _,
        }
    ));

    let tr = trust(&server, crates_of(repo.path()), &config.release_workflow).await;
    assert_eq!(tr.failures(), Vec::<String>::new());
}

/// `check trust` also fails when the GitHub trusted publisher entry is present
/// but crates.io still reports `trustpub_only: false` under default settings.
#[tokio::test]
async fn trust_fails_when_trustpub_only_is_disabled() {
    let suite = Suite::new("registry-trust-disabled");
    let repo = repository(
        &suite,
        "disabled",
        "owners: [any-victor]",
        &["demo", "demo-core"],
        &[],
    );
    let config = Config::load(&repo.path().join(common::TEST_CONFIG_FILE)).unwrap();
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    owned_by(&server, "demo-core", &["any-victor"]).await;
    allow_token_publishes(&server, "demo").await;
    entries(&server, "demo", &["release.yml"]).await;
    entries(&server, "demo-core", &["release.yml"]).await;
    let report = trust(&server, crates_of(repo.path()), &config.release_workflow).await;
    let trust_check::Report::Set {
        crates,
        repository: _,
        workflow: _,
    } = &report
    else {
        panic!("{report:?}");
    };
    assert_eq!(crates[0].state, trust_check::State::AllowsTokens);
    assert_eq!(crates[1].state, trust_check::State::Trusted);
    let failures = report.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("verctl release trust demo"),
        "{failures:?}"
    );
}
