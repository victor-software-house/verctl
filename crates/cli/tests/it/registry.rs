mod new_crates;
mod onboarding;
mod trust;

use std::path::Path;

use indoc::formatdoc;
use serde_json::{Value, json};
use tokio::task;
use verctl::config::Config;
use verctl::github::Repo;
use verctl::registry_check::{Crate, Evidence, Report, State, TrustpubOnly};
use verctl::registry_token::NewCrates;
use verctl::{github, registry_check, trust_check, versions};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;
use crate::common::{Root, Suite};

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
    common::write_workspace(root, members, "0.7.0");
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
