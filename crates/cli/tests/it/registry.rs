//! The `registry` and `trust` checks against a recorded crates.io API and a
//! repository whose default branch has some of the crates.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "fixture setup unwraps; a broken fixture fails the test"
)]

use std::path::Path;

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use tokio::task;
use verctl::config::Config;
use verctl::github::{self, Repo};
use verctl::registry_check::{self, Crate, Evidence, Origin, Report, State, TrustpubOnly};
use verctl::registry_token::{NewCrates, OWNER};
use verctl::{trust_check, versions};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{self, Root, Suite};

/// The repository [`common::on_default_branch`] names as `origin`.
fn acme_demo() -> Repo {
    github::parse_slug("acme/demo").unwrap()
}

/// A crate manifest at `<dir>/Cargo.toml` that names `name`.
fn write_crate(root: &Root<'_>, dir: &str, name: &str, version: &str) {
    root.file(
        format!("{dir}/Cargo.toml"),
        formatdoc! {r#"
            [package]
            name = "{name}"
            version = "{version}"
            edition = "2024"
        "#},
    );
}

/// [`repository_at`] with each default-branch package at `0.1.0`.
fn repository<'suite>(
    suite: &'suite Suite,
    name: &str,
    top: &str,
    existing: &[&str],
    added: &[&str],
) -> Root<'suite> {
    repository_at(suite, name, top, existing, added, "0.1.0")
}

/// A repository whose default branch has a package for each of `existing`,
/// at `<name>/Cargo.toml` and `existing_version`, and whose working tree adds
/// one at `0.0.0` for each of `added`, as a pull request would. `.ctl/ver.yaml`
/// declares them all, after the top-level `top`.
fn repository_at<'suite>(
    suite: &'suite Suite,
    name: &str,
    top: &str,
    existing: &[&str],
    added: &[&str],
    existing_version: &str,
) -> Root<'suite> {
    let dir = suite.scenario(name);
    let packages: String = existing
        .iter()
        .chain(added)
        .map(|name| {
            formatdoc! {"
                - name: {name}
                  path: {name}/Cargo.toml
            "}
        })
        .collect();
    let _ = common::write_config(
        &dir,
        &formatdoc! {"
            {top}
            packages:
            {packages}"},
    );
    for pkg in existing {
        write_crate(&dir, pkg, pkg, existing_version);
    }
    common::on_default_branch(&dir);
    for pkg in added {
        write_crate(&dir, pkg, pkg, "0.0.0");
    }
    dir
}

/// A virtual workspace at `root` whose members are `members`, each at the
/// shared version `0.7.0`.
fn write_workspace(root: &Root<'_>, members: &[&str]) {
    let listed = members
        .iter()
        .map(|name| format!(r#""{name}""#))
        .collect::<Vec<_>>()
        .join(", ");
    root.file(
        "Cargo.toml",
        formatdoc! {r#"
            [workspace]
            resolver = "3"
            members = [{listed}]

            [workspace.package]
            version = "0.7.0"
            edition = "2024"
        "#},
    );
    for name in members {
        root.file(format!("{name}/src/lib.rs"), "");
        root.file(
            format!("{name}/Cargo.toml"),
            formatdoc! {r#"
                [package]
                name = "{name}"
                version.workspace = true
                edition.workspace = true
            "#},
        );
    }
}

/// The crates of the repository at `root`, placed against `origin/main`.
fn crates_of(root: &Path) -> Vec<Crate> {
    let config = Config::load(&root.join(common::TEST_CONFIG_FILE)).unwrap();
    registry_check::crates(&config, root, &versions::stock_candidates()).unwrap()
}

/// crates.io lists `logins` as the user owners of `name` and defaults its
/// `trustpub_only` setting to `true` (override with [`allow_token_publishes`]).
async fn owned_by(server: &MockServer, name: &str, logins: &[&str]) {
    let users: Vec<Value> = logins
        .iter()
        .enumerate()
        .map(|(id, login)| {
            json!({
                "id": id,
                "login": login,
                "kind": "user",
                "url": format!("https://github.com/{login}"),
                "name": null,
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/owners")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "users": users })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .with_priority(10)
        .mount(server)
        .await;
}

/// Override crates.io's `GET /crates/{name}` to report `trustpub_only: false`.
async fn allow_token_publishes(server: &MockServer, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "crate": { "trustpub_only": false } })),
        )
        .with_priority(1)
        .mount(server)
        .await;
}

/// crates.io does not know `name`.
async fn absent(server: &MockServer, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/owners")))
        .respond_with(ResponseTemplate::new(404))
        .mount(server)
        .await;
}

/// The newest version of `name` has `trustpub_data` as its record.
async fn newest(server: &MockServer, name: &str, trustpub_data: Value) {
    Mock::given(method("GET"))
        .and(path(format!("/crates/{name}/versions")))
        .and(query_param("sort", "date"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": [{ "num": "0.1.0", "trustpub_data": trustpub_data }],
            "meta": { "total": 1, "next_page": null },
        })))
        .mount(server)
        .await;
}

/// `name` has one trusted publisher entry for `acme/demo` per file of
/// `workflows`, served only to the token `t0ken`.
async fn entries(server: &MockServer, name: &str, workflows: &[&str]) {
    let configs: Vec<Value> = workflows
        .iter()
        .enumerate()
        .map(|(id, workflow)| {
            json!({
                "id": id,
                "crate": name,
                "repository_owner": "acme",
                "repository_owner_id": 9,
                "repository_name": "demo",
                "workflow_filename": workflow,
                "environment": null,
                "created_at": "2026-11-13T00:00:00Z",
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param("crate", name))
        .and(header("authorization", "t0ken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "github_configs": configs,
            "meta": { "total": workflows.len(), "next_page": null },
        })))
        .mount(server)
        .await;
}

/// crates.io refuses `name`'s entries to the token: its user does not own the
/// crate.
async fn refused(server: &MockServer, name: &str) {
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param("crate", name))
        .and(header("authorization", "t0ken"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "errors": [{ "detail": "You are not an owner of this crate" }],
        })))
        .mount(server)
        .await;
}

/// `registry` over `crates` against `server`, off the async runtime as the
/// command runs it.
async fn registry(server: &MockServer, crates: Vec<Crate>) -> Report {
    let api = server.uri();
    task::spawn_blocking(move || {
        registry_check::prove_registry(&crates, &api, &acme_demo(), &NewCrates::Off)
    })
    .await
    .expect("join blocking registry check")
    .expect("prove_registry result")
}

/// `trust` with the token `t0ken` over `crates` against `server`, naming
/// `workflow`.
async fn trust(server: &MockServer, crates: Vec<Crate>, workflow: &str) -> trust_check::Report {
    let api = server.uri();
    let workflow = workflow.to_owned();
    task::spawn_blocking(move || {
        trust_check::prove(
            &crates,
            &api,
            "t0ken",
            &acme_demo(),
            &workflow,
            &NewCrates::Off,
        )
    })
    .await
    .expect("join blocking trust check")
    .expect("trust_check::prove result")
}

/// Every crate is ready: each exists and lists `any-victor`. The newest
/// version's trusted publishing is evidence only, so a token upload passes.
#[tokio::test]
async fn every_crate_is_ready() {
    let suite = Suite::new("registry-every-crate");
    let repo = repository(
        &suite,
        "ready",
        "owners: [any-victor]",
        &["demo", "demo-core"],
        &[],
    );
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["Any-Victor", "alice"]).await;
    owned_by(&server, "demo-core", &["any-victor"]).await;
    newest(
        &server,
        "demo",
        json!({ "provider": "github", "repository": "Acme/Demo", "run_id": "1", "sha": "aaa" }),
    )
    .await;
    newest(&server, "demo-core", Value::Null).await;
    let report = registry(&server, crates_of(repo.path())).await;
    assert_eq!(report.failures(), Vec::<String>::new());
    assert_eq!(report.notices(), Vec::<String>::new());
    let trusted: Vec<&Evidence> = report
        .crates
        .iter()
        .map(|row| match &row.state {
            State::Present {
                trusted,
                owners: _,
                expected: _,
                lacking: _,
                trustpub_only: TrustpubOnly::Enforced,
            } => trusted,
            State::Present {
                trustpub_only: TrustpubOnly::Unprotected | TrustpubOnly::Allowed,
                owners: _,
                expected: _,
                lacking: _,
                trusted: _,
            }
            | State::Missing
            | State::New
            | State::Creates
            | State::NotAtZero { version: _ } => {
                panic!("{row:?}")
            }
        })
        .collect();
    assert_eq!(
        trusted,
        [
            &Evidence::ThisRepository {
                repository: "Acme/Demo".into()
            },
            &Evidence::Untrusted
        ]
    );
    assert_eq!(trusted[0].label(), "trusted from Acme/Demo");
    assert_eq!(trusted[1].label(), "not trusted");
}

/// An owner is missing: the failure names the crate, the missing login, and
/// the owners crates.io found.
#[tokio::test]
async fn an_owner_is_missing() {
    let suite = Suite::new("registry-missing-owner");
    let repo = repository(&suite, "missing", "owners: [any-victor]", &["demo"], &[]);
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["alice"]).await;
    newest(&server, "demo", Value::Null).await;
    let report = registry(&server, crates_of(repo.path())).await;
    let failures = report.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].starts_with("demo: lacks owner any-victor on crates.io, which lists alice"),
        "{failures:?}"
    );
}

/// Without `owners`, the owner proof is skipped with a notice, and the crate
/// passes whoever owns it.
#[tokio::test]
async fn no_owners_skips_the_owner_proof() {
    let suite = Suite::new("registry-no-owners");
    let repo = repository(&suite, "no-owners", "", &["demo"], &[]);
    let server = MockServer::start().await;
    owned_by(&server, "demo", &["alice"]).await;
    newest(&server, "demo", Value::Null).await;
    let report = registry(&server, crates_of(repo.path())).await;
    assert_eq!(report.failures(), Vec::<String>::new());
    assert_eq!(
        report.notices(),
        ["demo: owner proof skipped; set owners in .config/ver.toml to prove them"]
    );
}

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

/// A rerun repeats the proof: after the bootstrap, the same check repeats
/// every request and passes.
#[tokio::test]
async fn a_rerun_repeats_the_proof() {
    let suite = Suite::new("registry-rerun");
    let repo = repository_at(
        &suite,
        "rerun",
        "owners: [any-victor]",
        &["demo-extra"],
        &[],
        "0.0.0",
    );
    let server = MockServer::start().await;
    absent(&server, "demo-extra").await;
    assert_eq!(
        registry(&server, crates_of(repo.path()))
            .await
            .failures()
            .len(),
        1
    );
    server.reset().await;
    owned_by(&server, "demo-extra", &["any-victor"]).await;
    newest(&server, "demo-extra", Value::Null).await;
    let report = registry(&server, crates_of(repo.path())).await;
    assert_eq!(report.failures(), Vec::<String>::new());
}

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
