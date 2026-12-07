use indoc::indoc;
use serde_json::Value;
use verctl::registry_check::Origin;
use wiremock::MockServer;

use super::{absent, crates_of, newest, owned_by, registry, write_crate, write_workspace};
use crate::common;
use crate::common::Suite;

/// A pull request that introduces `.ctl/ver.yaml` for an existing workspace
/// classifies every crate as `Origin::PullRequest`, so `check registry` passes
/// with bootstrap notices instead of requiring bootstrap before `.ctl/ver.yaml`
/// lands on the default branch.
#[tokio::test]
async fn pr_introducing_ver_yaml_marks_existing_crates_as_pull_request() {
    let suite = Suite::new("registry-pr-ver-yaml");
    let dir = suite.scenario("workspace");
    write_workspace(&dir, &["demo-core", "demo-cli"]);
    common::on_default_branch(&dir);
    let _ = common::write_config(
        &dir,
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let crates = crates_of(dir.path());
    let placed: Vec<(&str, Origin)> = crates
        .iter()
        .map(|listed| (listed.name.as_str(), listed.origin))
        .collect();
    assert_eq!(
        placed,
        [
            ("demo-core", Origin::PullRequest),
            ("demo-cli", Origin::PullRequest),
        ]
    );
    let server = MockServer::start().await;
    absent(&server, "demo-core").await;
    absent(&server, "demo-cli").await;
    let report = registry(&server, crates).await;
    assert_eq!(report.failures(), Vec::<String>::new());
    assert_eq!(report.notices().len(), 2);
}

/// A pull request that removes `publish = false` from a workspace crate
/// already on the default branch classifies it as `Origin::PullRequest`.
#[tokio::test]
async fn pr_making_unpublishable_crate_publishable_marks_it_as_pull_request() {
    let suite = Suite::new("registry-pr-unpublishable");
    let dir = suite.scenario("workspace");
    let _ = common::write_config(
        &dir,
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    write_workspace(&dir, &["demo-core", "demo-extra"]);
    dir.file(
        "demo-extra/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-extra"
            version.workspace = true
            edition.workspace = true
            publish = false
        "#},
    );
    common::on_default_branch(&dir);
    dir.file(
        "demo-extra/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-extra"
            version.workspace = true
            edition.workspace = true
        "#},
    );
    let crates = crates_of(dir.path());
    let placed: Vec<(&str, Origin)> = crates
        .iter()
        .map(|listed| (listed.name.as_str(), listed.origin))
        .collect();
    assert_eq!(
        placed,
        [
            ("demo-core", Origin::DefaultBranch),
            ("demo-extra", Origin::PullRequest),
        ]
    );
    let server = MockServer::start().await;
    owned_by(&server, "demo-core", &["any-victor"]).await;
    newest(&server, "demo-core", Value::Null).await;
    absent(&server, "demo-extra").await;
    let report = registry(&server, crates).await;
    assert_eq!(report.failures(), Vec::<String>::new());
    assert_eq!(
        report.notices(),
        [
            "demo-extra: not on crates.io yet; it needs `verctl release bootstrap demo-extra` once it lands on the default branch"
        ]
    );
}

/// A pull request that switches a configured package off `publisher: none`
/// classifies its crates as `Origin::PullRequest`.
#[tokio::test]
async fn pr_enabling_publisher_from_none_marks_crate_as_pull_request() {
    let suite = Suite::new("registry-pr-enable-pub");
    let dir = suite.scenario("workspace");
    let _ = common::write_config(
        &dir,
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: demo/Cargo.toml
                publisher: none
        "},
    );
    write_crate(&dir, "demo", "demo", "0.0.0");
    common::on_default_branch(&dir);
    let _ = common::write_config(
        &dir,
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: demo/Cargo.toml
        "},
    );
    let crates = crates_of(dir.path());
    assert_eq!(crates.len(), 1);
    assert_eq!(crates[0].origin, Origin::PullRequest);
    let server = MockServer::start().await;
    absent(&server, "demo").await;
    let report = registry(&server, crates).await;
    assert_eq!(report.failures(), Vec::<String>::new());
    assert_eq!(
        report.notices(),
        [
            "demo: not on crates.io yet; it needs `verctl release bootstrap demo` once it lands on the default branch"
        ]
    );
}
