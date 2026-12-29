mod assets;
mod outputs;
mod packslip;

use std::{
    fs,
    path::{Path, PathBuf},
};

use indoc::{formatdoc, indoc};
use rstest::rstest;
use serde_json::json;
use tokio::task::spawn_blocking;
use verctl_core::stop::Record;
use verctl_git::VersionCommit;
use verctl_github::ReleaseState;
use verctl_registry::{
    CRATES_IO_INDEX, Check,
    npm::{GITHUB_PACKAGES_REGISTRY, NPM_REGISTRY},
};
use verctl_test_support::{Root, Suite};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

use super::{
    Count, PUBLIC, Package, PackageState, QueryContext, Registry, group, state_of, uploads_listed,
};
use crate::{assets::MatrixTarget, publish, publisher::Upload};

fn entry(name: &str, version: &str) -> publish::Entry {
    publish::Entry {
        name: name.into(),
        version: version.into(),
        noun: "crate".into(),
        label: "cargo".into(),
        argv: vec!["cargo".into(), "publish".into()],
    }
}

fn at(sha: &str, depth: usize) -> VersionCommit {
    VersionCommit::new(sha.into(), depth)
}

fn target(id: &str) -> MatrixTarget {
    MatrixTarget {
        id: id.into(),
        machine: id.into(),
        labels: vec![format!("{id}-runner")],
        os: "os".into(),
        arch: "arch".into(),
        triple: "triple".into(),
        asset: format!("demo-{id}.tar.gz"),
    }
}

fn finished(assets: &[&str]) -> ReleaseState {
    ReleaseState {
        tag: Some("a".repeat(40)),
        release: true,
        draft: false,
        immutable: false,
        assets: assets.iter().map(|name| (*name).to_owned()).collect(),
        stop: Record::Absent,
    }
}

fn draft(assets: &[&str]) -> ReleaseState {
    ReleaseState {
        draft: true,
        ..finished(assets)
    }
}

fn immutable(assets: &[&str]) -> ReleaseState {
    ReleaseState {
        immutable: true,
        ..finished(assets)
    }
}

fn incomplete(name: &str, version: &str, commit: VersionCommit) -> PackageState {
    state_of(
        &entry(name, version),
        commit,
        Registry::Missing,
        &ReleaseState::default(),
        &[],
        "v0.4.6",
        None,
    )
}

/// How a test upload's registry query answers.
#[derive(Clone, Copy)]
enum Answer {
    Listed,
    Unlisted,
    /// The query cannot run, so the lookup fails.
    Fails,
}

/// An upload named `name` whose query appends `name` to `dir/calls`, then
/// answers as `answer` specifies.
fn upload(dir: &Root<'_>, name: &str, answer: Answer) -> Upload {
    let reply = match answer {
        Answer::Listed => "echo 0.4.0",
        Answer::Unlisted | Answer::Fails => "exit 1",
    };
    let script = dir.file(
        format!("{name}.sh"),
        formatdoc! {r#"
            echo {name} >> "{calls}"
            {reply}
        "#, calls = dir.path().join("calls").display()},
    );
    let argv = match answer {
        Answer::Listed | Answer::Unlisted => {
            vec!["sh".to_owned(), script.display().to_string()]
        }
        Answer::Fails => vec![dir.path().join("no-such-query").display().to_string()],
    };
    Upload {
        name: name.into(),
        version: "0.4.0".into(),
        manifest: dir.path().join("Cargo.toml"),
        argv: vec!["true".into()],
        check: Check::Query {
            argv,
            dir: dir.path().to_path_buf(),
        },
        workspace_deps: Vec::new(),
        npm: None,
    }
}

fn calls(dir: &Path) -> String {
    fs::read_to_string(dir.join("calls")).unwrap_or_default()
}

/// A release whose Release is no draft has not started, so the answer
/// stops at the first unlisted upload and the rest are never asked.
#[test]
fn a_release_not_started_asks_up_to_its_first_unlisted_upload() {
    let suite = Suite::new("pending-not-started");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Listed),
        upload(&dir, "b", Answer::Unlisted),
        upload(&dir, "c", Answer::Listed),
    ];
    let listed = uploads_listed(&uploads, "crate", &ReleaseState::default(), PUBLIC, None).unwrap();
    assert!(!listed);
    assert_eq!(
        calls(dir.path()),
        indoc! {"
            a
            b
        "}
    );
}

/// A draft means a run started, so every upload is counted; one crate of
/// three live is partial, and their shared noun names them.
#[test]
fn some_crates_live_is_a_partial_release() {
    let suite = Suite::new("pending-partial");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Listed),
        upload(&dir, "b", Answer::Unlisted),
        upload(&dir, "c", Answer::Unlisted),
    ];
    let mut count = Count::default();
    let listed = uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
    assert!(!listed);
    let partial = count.partial("v0.4.0".into(), Record::Unreadable).unwrap();
    assert_eq!((partial.live, partial.total), (Some(1), 3));
    assert_eq!(partial.noun, "crates");
    assert_eq!(partial.stop, Record::Unreadable);
}

/// A lookup that fails after the first unlisted upload leaves the count
/// unknown, and the plan goes on: the release is incomplete either way.
#[test]
fn a_started_release_still_plans_when_a_later_lookup_fails() {
    let suite = Suite::new("pending-later-fail");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Listed),
        upload(&dir, "b", Answer::Unlisted),
        upload(&dir, "c", Answer::Fails),
    ];
    let mut count = Count::default();
    let listed = uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
    assert!(!listed);
    let partial = count.partial("v0.4.0".into(), Record::Absent).unwrap();
    assert_eq!((partial.live, partial.total), (None, 3));
}

/// A failed lookup does not stop the tag's later lookups, so a package
/// sharing the tag that is live still reads as listed.
#[test]
fn a_failed_lookup_leaves_later_packages_asked() {
    let suite = Suite::new("pending-failed-lookup");
    let dir = suite.scenario("uploads");
    let release = draft(&[]);
    let mut count = Count::default();
    let first = [
        upload(&dir, "a", Answer::Unlisted),
        upload(&dir, "b", Answer::Fails),
    ];
    assert!(!uploads_listed(&first, "crate", &release, PUBLIC, Some(&mut count)).unwrap());
    let second = [upload(&dir, "c", Answer::Listed)];
    assert!(uploads_listed(&second, "crate", &release, PUBLIC, Some(&mut count)).unwrap());
    assert_eq!(
        calls(dir.path()),
        indoc! {"
            a
            c
        "}
    );
    let partial = count.partial("v0.4.0".into(), Record::Absent).unwrap();
    assert_eq!((partial.live, partial.total), (None, 3));
}

/// An unknown count with no upload known to be live is not partial.
#[test]
fn an_unknown_count_with_nothing_live_is_not_partial() {
    let suite = Suite::new("pending-unknown-count");
    let dir = suite.scenario("uploads");
    let uploads = [
        upload(&dir, "a", Answer::Unlisted),
        upload(&dir, "b", Answer::Fails),
    ];
    let mut count = Count::default();
    uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
    assert!(count.partial("v0.4.0".into(), Record::Absent).is_none());
}

/// Before any upload is unlisted, a failed lookup still fails the plan.
#[test]
fn a_failed_first_lookup_fails_the_plan() {
    let suite = Suite::new("pending-first-fail");
    let dir = suite.scenario("uploads");
    let uploads = [upload(&dir, "a", Answer::Fails)];
    let mut count = Count::default();
    let error =
        uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"spawn driver command: No such file or directory (os error 2)"
    );
}

/// Mixed nouns under one tag read as packages.
#[test]
fn mixed_nouns_are_packages() {
    let suite = Suite::new("pending-mixed-nouns");
    let dir = suite.scenario("uploads");
    let mut count = Count::default();
    let release = draft(&[]);
    uploads_listed(
        &[upload(&dir, "a", Answer::Listed)],
        "crate",
        &release,
        PUBLIC,
        Some(&mut count),
    )
    .unwrap();
    uploads_listed(
        &[upload(&dir, "b", Answer::Unlisted)],
        "package",
        &release,
        PUBLIC,
        Some(&mut count),
    )
    .unwrap();
    let partial = count.partial("v1.0.0".into(), Record::Absent).unwrap();
    assert_eq!(partial.noun, "packages");
}

#[rstest]
#[case::all_listed(Answer::Listed)]
#[case::none_listed(Answer::Unlisted)]
fn none_or_every_upload_live_is_not_partial(#[case] answer: Answer) {
    let suite = Suite::new("pending-none-or-all");
    let dir = suite.scenario("uploads");
    let uploads = [upload(&dir, "a", answer), upload(&dir, "b", answer)];
    let mut count = Count::default();
    uploads_listed(&uploads, "crate", &draft(&[]), PUBLIC, Some(&mut count)).unwrap();
    assert!(count.partial("v1.0.0".into(), Record::Absent).is_none());
}

/// Two packages whose versions different commits set are one entry of the
/// plan, at HEAD.
#[test]
fn packages_bumped_at_different_commits_are_planned_at_head() {
    let pending = group(vec![
        incomplete("core", "0.3.1", at("head", 0)),
        incomplete("app", "0.2.1", at("head", 0)),
    ]);
    let shas: Vec<&str> = pending.commits.iter().map(|c| c.sha.as_str()).collect();
    assert_eq!(shas, ["head"]);
    let packages = &pending.at("head").unwrap().packages;
    assert_eq!(
        packages,
        &[
            Package {
                name: "core".into(),
                version: "0.3.1".into(),
                listed: false,
            },
            Package {
                name: "app".into(),
                version: "0.2.1".into(),
                listed: false,
            },
        ]
    );
}

#[test]
fn a_push_after_a_finished_release_is_nothing_to_release() {
    let declared = [target("darwin-arm64"), target("linux-x64")];
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Listed,
        &finished(&["demo-darwin-arm64.tar.gz", "demo-linux-x64.tar.gz"]),
        &declared,
        "v0.4.6",
        None,
    );
    assert!(group(vec![state]).is_empty());
}

#[test]
fn a_registry_that_lacks_the_version_is_incomplete() {
    let state = state_of(
        &entry("demo", "0.4.6"),
        at("aaa", 0),
        Registry::Missing,
        &finished(&[]),
        &[],
        "v0.4.6",
        None,
    );
    assert!(!group(vec![state]).is_empty());
}

#[rstest]
#[case::github_packages_uses_github_token(
    Check::Npm {
        registry: GITHUB_PACKAGES_REGISTRY.to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    Some("gh_tok")
)]
#[case::github_packages_explicit_registry_token_wins(
    Check::Npm {
        registry: "https://npm.pkg.github.com/".to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    Some("reg_tok"),
    Some("gh_tok"),
    Some("reg_tok")
)]
#[case::npmjs_never_receives_github_token(
    Check::Npm {
        registry: NPM_REGISTRY.to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    None
)]
#[case::spoofed_host_never_receives_github_token(
    Check::Npm {
        registry: "https://npm.pkg.github.com.evil.example".to_owned(),
        name: "@acme/pkg".to_owned(),
    },
    None,
    Some("gh_tok"),
    None
)]
#[case::query_never_receives_github_token(
    Check::Query {
        argv: vec!["true".to_owned()],
        dir: PathBuf::from("."),
    },
    None,
    Some("gh_tok"),
    None
)]
fn query_context_routes_github_token_only_to_github_packages(
    #[case] check: Check,
    #[case] token: Option<&str>,
    #[case] github_token: Option<&str>,
    #[case] expected: Option<&str>,
) {
    let ctx = QueryContext {
        index: CRATES_IO_INDEX,
        env: &[],
        token,
        github_token,
    };
    assert_eq!(ctx.token_for(&check), expected);
}

#[tokio::test]
async fn uploads_listed_does_not_leak_github_token_to_other_npm_registries() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/@acme%2fother"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let listed = spawn_blocking(move || {
        let upload = Upload::builder()
            .name("@acme/other".to_owned())
            .version("1.0.0".to_owned())
            .manifest(PathBuf::from("package.json"))
            .argv(vec!["true".to_owned()])
            .check(Check::Npm {
                registry: uri,
                name: "@acme/other".to_owned(),
            })
            .workspace_deps(Vec::new())
            .build();
        let asked = QueryContext {
            index: CRATES_IO_INDEX,
            env: &[],
            token: None,
            github_token: Some("gh_secret"),
        };
        uploads_listed(&[upload], "package", &ReleaseState::default(), asked, None)
    })
    .await
    .expect("join")
    .expect("unlisted check");
    assert!(!listed);

    let requests = server.received_requests().await.expect("recorded requests");
    assert_eq!(requests.len(), 1);
    assert!(
        !requests[0].headers.contains_key("authorization"),
        "pending must not forward github_token to non-GitHub npm registries"
    );
}

#[tokio::test]
async fn uploads_listed_accepts_head_405_ranged_get_206_with_explicit_token() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let tarball_path = "/download/@acme/priv/1.0.0/priv.tgz";

    Mock::given(method("GET"))
        .and(path("/@acme%2fpriv"))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": { "dist": { "tarball": format!("{uri}{tarball_path}") } } }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(path(tarball_path))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(405))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(tarball_path))
        .and(header("range", "bytes=0-0"))
        .and(header("authorization", "Bearer reg_tok"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(b"x".as_slice()))
        .expect(1)
        .mount(&server)
        .await;

    let (listed, live, total) = spawn_blocking(move || {
        let upload = Upload::builder()
            .name("@acme/priv".to_owned())
            .version("1.0.0".to_owned())
            .manifest(PathBuf::from("package.json"))
            .argv(vec!["true".to_owned()])
            .check(Check::Npm {
                registry: uri,
                name: "@acme/priv".to_owned(),
            })
            .workspace_deps(Vec::new())
            .build();
        let asked = QueryContext {
            index: CRATES_IO_INDEX,
            env: &[],
            token: Some("reg_tok"),
            github_token: Some("gh_unused"),
        };
        let mut count = Count::default();
        let listed = uploads_listed(&[upload], "package", &draft(&[]), asked, Some(&mut count))?;
        Ok::<_, anyhow::Error>((listed, count.live, count.total))
    })
    .await
    .expect("join")
    .expect("listed via ranged GET fallback");
    assert!(listed);
    assert_eq!((live, total), (1, 1));
}
