use indoc::{formatdoc, indoc};
use serde_json::Value;
use verctl::registry_check::{Origin, State};
use wiremock::MockServer;

use super::{
    absent, crates_of, newest, owned_by, registry, repository, repository_at, write_crate,
    write_workspace,
};
use crate::common;
use crate::common::{Root, Suite};

/// A workspace whose default branch has member `demo`, and whose working
/// tree adds member `demo-extra` at `0.0.0`, as a pull request would.
fn workspace_adding_a_member<'suite>(suite: &'suite Suite, name: &str) -> Root<'suite> {
    let dir = suite.scenario(name);
    let _ = common::write_config(
        &dir,
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let root = |members: &str| {
        formatdoc! {r#"
            [workspace]
            resolver = "3"
            members = [{members}]

            [workspace.package]
            version = "0.1.0"
            edition = "2024"
        "#}
    };
    dir.file("Cargo.toml", root(r#""demo""#));
    write_crate(&dir, "demo", "demo", "0.1.0");
    dir.file("demo/src/lib.rs", "");
    common::on_default_branch(&dir);
    dir.file("Cargo.toml", root(r#""demo", "demo-extra""#));
    write_crate(&dir, "demo-extra", "demo-extra", "0.0.0");
    dir.file("demo-extra/src/lib.rs", "");
    dir
}

/// A new crate on a pull request: a workspace counts each member, and the
/// member the default branch lacks passes, with a notice that it needs its
/// bootstrap once it lands.
#[tokio::test]
async fn a_new_crate_on_a_pull_request() {
    let suite = Suite::new("registry-new-crate-pr");
    let repo = workspace_adding_a_member(&suite, "pr");
    let crates = crates_of(repo.path());
    let placed: Vec<(&str, Origin)> = crates
        .iter()
        .map(|listed| (listed.name.as_str(), listed.origin))
        .collect();
    assert_eq!(
        placed,
        [
            ("demo", Origin::DefaultBranch),
            ("demo-extra", Origin::PullRequest)
        ]
    );
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    newest(&server, "demo", Value::Null).await;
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

/// A new crate with owners set: with `owners: [any-victor]`, a crate neither
/// the default branch nor crates.io has runs no owner proof, and gets the
/// bootstrap notice.
#[tokio::test]
async fn a_new_crate_with_owners_set() {
    let suite = Suite::new("registry-new-crate-owners");
    let repo = repository(
        &suite,
        "new",
        "owners: [any-victor]",
        &["demo"],
        &["demo-extra"],
    );
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    newest(&server, "demo", Value::Null).await;
    absent(&server, "demo-extra").await;
    let report = registry(&server, crates_of(repo.path())).await;
    assert_eq!(report.failures(), Vec::<String>::new());
    assert_eq!(report.crates[1].state, State::New);
    assert_eq!(report.crates[1].origin, Origin::PullRequest);
    assert_eq!(report.notices().len(), 1);
}

/// A new crate whose name crates.io has: the owner proof applies as to any
/// other crate, so `alice`'s crate fails.
#[tokio::test]
async fn a_new_crate_whose_name_crates_io_has() {
    let suite = Suite::new("registry-name-taken");
    let repo = repository(
        &suite,
        "taken",
        "owners: [any-victor]",
        &[],
        &["demo-extra"],
    );
    let server = MockServer::start().await;
    owned_by(&server, "demo-extra", &["alice"]).await;
    newest(&server, "demo-extra", Value::Null).await;
    let report = registry(&server, crates_of(repo.path())).await;
    assert_eq!(report.crates[0].origin, Origin::PullRequest);
    let failures = report.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0]
            .starts_with("demo-extra: lacks owner any-victor on crates.io, which lists alice"),
        "{failures:?}"
    );
}

/// A crate the default branch has at `0.0.0` and the registry lacks fails,
/// named as missing from crates.io, with `verctl release bootstrap <name>` as
/// the fix.
#[tokio::test]
async fn a_crate_the_default_branch_has_and_the_registry_lacks() {
    let suite = Suite::new("registry-default-missing");
    let repo = repository_at(
        &suite,
        "missing",
        "owners: [any-victor]",
        &["demo-extra"],
        &[],
        "0.0.0",
    );
    let server = MockServer::start().await;
    absent(&server, "demo-extra").await;
    let report = registry(&server, crates_of(repo.path())).await;
    assert_eq!(report.crates[0].state, State::Missing);
    assert_eq!(
        report.failures(),
        [
            "demo-extra: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-extra` at the default branch's tip"
        ]
    );
}

/// A standalone package neither crates.io nor the default branch has, at a
/// version other than `0.0.0`, fails naming the crate, the version, and
/// `0.0.0`, and says `verctl release bootstrap` publishes it there.
#[tokio::test]
async fn registry_fails_a_new_standalone_crate_off_zero() {
    let suite = Suite::new("registry-off-zero");
    let repo = repository(
        &suite,
        "off-zero",
        indoc! {r#"
            owners: [any-victor]
            tags:
              template: "{name}@{version}"
        "#},
        &["demo"],
        &["demo-extra"],
    );
    write_crate(&repo, "demo-extra", "demo-extra", "0.2.0");
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["any-victor"]).await;
    newest(&server, "demo", Value::Null).await;
    absent(&server, "demo-extra").await;
    let report = registry(&server, crates_of(repo.path())).await;
    assert_eq!(report.crates[1].origin, Origin::PullRequest);
    assert_eq!(
        report.crates[1].state,
        State::NotAtZero {
            version: "0.2.0".into()
        }
    );
    assert_eq!(
        report.failures(),
        [
            "demo-extra: not on crates.io, and its version 0.2.0 is not 0.0.0; a never-published standalone package starts at 0.0.0, which `verctl release bootstrap demo-extra` publishes"
        ]
    );
}

/// A workspace member first publishes at the group's version, so the `0.0.0`
/// rule leaves it out: one the default branch has fails as missing, one it
/// lacks passes with the bootstrap notice, both at `0.7.0`.
#[tokio::test]
async fn registry_exempts_a_workspace_member() {
    let suite = Suite::new("registry-exempt-member");
    let dir = suite.scenario("workspace");
    let _ = common::write_config(
        &dir,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    write_workspace(&dir, &["demo-core"]);
    common::on_default_branch(&dir);
    write_workspace(&dir, &["demo-core", "demo-cli"]);
    let crates = crates_of(dir.path());
    assert_eq!(crates.len(), 2);
    for listed in &crates {
        assert_eq!(listed.version, "0.7.0");
        assert!(!listed.standalone);
    }
    let server = MockServer::start().await;
    absent(&server, "demo-core").await;
    absent(&server, "demo-cli").await;
    let report = registry(&server, crates).await;
    let state = |name: &str| {
        &report
            .crates
            .iter()
            .find(|row| row.name == name)
            .unwrap()
            .state
    };
    assert_eq!(state("demo-core"), &State::Missing);
    assert_eq!(state("demo-cli"), &State::New);
    assert_eq!(
        report.failures(),
        [
            "demo-core: missing from crates.io, though the default branch has it; run `verctl release bootstrap demo-core` at the default branch's tip"
        ]
    );
}
