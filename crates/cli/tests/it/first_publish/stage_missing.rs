use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request, ResponseTemplate};

use super::mocks::{
    accepts, draft_release_json, entries, entry, gh_not_found, known_on_crates_io,
    live_on_crates_io, pending_on_crates_io, published_release_json,
};
use super::{BOTH, OWNER_TOKEN, World, base, bootstrap, count, release, report, workspace};
use crate::common;
use crate::common::{Root, Suite, printed};

/// With `--stage-missing`, when only missing crates fail the release proof,
/// `release` opens the mutable draft Release at HEAD without publishing crates
/// or creating a tag.
/// It also clears `trust` missing-crate rows when `VERCTL_OWNER_TOKEN` runs
/// `trust`, accepts `VERCTL_NEW=false` beside `VERCTL_STAGE_MISSING=true` as
/// `release.yml` sets them, writes `staged=true` to `--github-output` and a
/// Markdown summary to `GITHUB_STEP_SUMMARY`, and exits zero with
/// `awaiting-bootstrap`.
#[tokio::test]
async fn stage_missing_opens_draft_and_writes_summary_without_publishing_or_tagging() {
    let suite = Suite::new("first-publish-stage-missing-draft");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let head = common::git(world.repo(), &["rev-parse", "HEAD"]);
    live_on_crates_io(&world, "demo-core", "0.6.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    let uri = world.github.uri();
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/git/ref/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/tags/v0.7.0"))
        .respond_with(gh_not_found())
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&world.github)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(draft_release_json(&uri, "v0.7.0", &head)),
        )
        .expect(1)
        .mount(&world.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(draft_release_json(&uri, "v0.7.0", &head)),
        )
        .mount(&world.github)
        .await;

    let gh_output = world.tools.path().join("github-output");
    let gh_summary = world.tools.path().join("github-summary.md");
    let output = base(
        &world,
        &[
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_OWNER_TOKEN", OWNER_TOKEN),
            ("VERCTL_NEW", "false"),
            ("VERCTL_STAGE_MISSING", "true"),
            ("GITHUB_STEP_SUMMARY", gh_summary.to_str().unwrap()),
        ],
    )
    .args(["--format", "json", "--color", "never", "release"])
    .args(["--crates-io-api", &world.api.uri()])
    .args(["--crates-io-index", &world.index.uri()])
    .args(["--github-output", gh_output.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(output.status.success(), "{}", printed(&output));
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "awaiting-bootstrap", "{parsed}");
    assert_eq!(parsed["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed["releases"],
        json!(["https://github.com/acme/demo/releases/tag/v0.7.0"]),
    );
    assert_eq!(world.token_calls(), Vec::<String>::new());
    assert_eq!(count(&world.github, "PATCH").await, 0);
    assert_eq!(world.tools.read("github-output"), "staged=true\n");
    assert_eq!(
        world.tools.read("github-summary.md"),
        indoc! {"
            ### Release staged — awaiting first-publish bootstrap

            Mutable draft Release staged at HEAD with all built assets; no crates published and no tag created.

            - Draft Release: https://github.com/acme/demo/releases/tag/v0.7.0

            | Crate | Status |
            |:--|:--|
            | `demo-cli` | missing from crates.io |

            Run locally on the default branch to create the missing crates, register OIDC trusted publishing, and publish the staged draft:

            ```sh
            verctl release bootstrap
            ```
        "}
    );
}

/// Point workspace member `member` at sibling `dep` (`=0.7.0`).
pub(super) fn link_member_dep(root: &Root<'_>, member: &str, dep: &str) {
    root.file(
        format!("{member}/Cargo.toml"),
        formatdoc! {r#"
            [package]
            name = "{member}"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            {dep} = {{ path = "../{dep}", version = "=0.7.0" }}
        "#},
    );
}

/// Shared mutable state behind [`staged_release`]'s GitHub mock routes.
struct StagedReleaseMock {
    uri: String,
    tag: String,
    head: String,
    draft_created: Arc<AtomicBool>,
    published: Arc<AtomicBool>,
}

impl StagedReleaseMock {
    fn tag_response(&self) -> ResponseTemplate {
        if !self.published.load(Ordering::SeqCst) {
            return gh_not_found();
        }
        ResponseTemplate::new(200).set_body_json(json!({
            "ref": format!("refs/tags/{}", self.tag),
            "node_id": "R",
            "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{}", self.tag),
            "object": {
                "type": "commit",
                "sha": self.head,
                "url": format!("https://api.github.com/repos/acme/demo/git/commits/{}", self.head),
            },
        }))
    }

    fn releases_list(&self) -> Value {
        if self.published.load(Ordering::SeqCst) {
            json!([published_release_json(&self.uri, &self.tag, &self.head)])
        } else if self.draft_created.load(Ordering::SeqCst) {
            json!([draft_release_json(&self.uri, &self.tag, &self.head)])
        } else {
            json!([])
        }
    }

    fn release_payload(&self) -> Value {
        if self.published.load(Ordering::SeqCst) {
            published_release_json(&self.uri, &self.tag, &self.head)
        } else {
            draft_release_json(&self.uri, &self.tag, &self.head)
        }
    }
}

/// Stateful GitHub Release mock for multi-pass bootstrap flows: tracks draft
/// creation (`POST /releases`) and publication (`PATCH /releases/1`), serving
/// the draft in `GET /releases` until published and serving the tag at `head`
/// once published.
pub(super) async fn staged_release(world: &World<'_>, tag: &str, head: &str) {
    let state = Arc::new(StagedReleaseMock {
        uri: world.github.uri(),
        tag: tag.to_owned(),
        head: head.to_owned(),
        draft_created: Arc::new(AtomicBool::new(false)),
        published: Arc::new(AtomicBool::new(false)),
    });
    let server = &world.github;

    let s = Arc::clone(&state);
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
        .respond_with(move |_: &Request| s.tag_response())
        .mount(server)
        .await;

    let s = Arc::clone(&state);
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/demo/releases/tags/{tag}")))
        .respond_with(move |_: &Request| {
            if s.published.load(Ordering::SeqCst) {
                ResponseTemplate::new(200).set_body_json(s.release_payload())
            } else {
                gh_not_found()
            }
        })
        .mount(server)
        .await;

    let s = Arc::clone(&state);
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(move |_: &Request| {
            ResponseTemplate::new(200).set_body_json(s.releases_list())
        })
        .mount(server)
        .await;

    let s = Arc::clone(&state);
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/releases"))
        .respond_with(move |_: &Request| {
            s.draft_created.store(true, Ordering::SeqCst);
            ResponseTemplate::new(201).set_body_json(draft_release_json(&s.uri, &s.tag, &s.head))
        })
        .mount(server)
        .await;

    let s = Arc::clone(&state);
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(move |_: &Request| {
            ResponseTemplate::new(200).set_body_json(s.release_payload())
        })
        .mount(server)
        .await;

    let s = Arc::clone(&state);
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/releases/1"))
        .respond_with(move |_: &Request| {
            s.published.store(true, Ordering::SeqCst);
            ResponseTemplate::new(200)
                .set_body_json(published_release_json(&s.uri, &s.tag, &s.head))
        })
        .mount(server)
        .await;
}

/// With `--stage-missing` and `VERCTL_TRUSTED_PUBLISHING_TOKEN`, CI publishes
/// an existing `trustpub_only` workspace prerequisite (`demo-core`) via OIDC
/// before returning `awaiting-bootstrap`, so a single local
/// `ver release bootstrap` can create and trust `demo-cli` and finalize the
/// staged draft Release without deadlocking.
#[tokio::test]
async fn stage_missing_publishes_existing_trustpub_prerequisite_then_bootstrap_finishes() {
    let suite = Suite::new("first-publish-stage-missing-oidc-prereq");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    link_member_dep(world.root(), "demo-cli", "demo-core");
    let head = world.commit("feat: add demo-cli depending on demo-core");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
    entries(
        &world.api,
        "demo-core",
        vec![entry("acme", "demo", "release.yml", 1)],
    )
    .await;
    entries(&world.api, "demo-cli", Vec::new()).await;
    accepts(&world.api, "demo-cli").await;
    staged_release(&world, "v0.7.0", &head).await;

    let gh_output = world.tools.path().join("github-output");
    let gh_summary = world.tools.path().join("github-summary.md");
    let ci_output = base(
        &world,
        &[
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
            ("VERCTL_STAGE_MISSING", "true"),
            ("GITHUB_STEP_SUMMARY", gh_summary.to_str().unwrap()),
        ],
    )
    .args(["--format", "json", "--color", "never", "release"])
    .args(["--crates-io-api", &world.api.uri()])
    .args(["--crates-io-index", &world.index.uri()])
    .args(["--github-output", gh_output.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(ci_output.status.success(), "{}", printed(&ci_output));
    let ci_report = report(&ci_output);
    assert_eq!(ci_report["outcome"], "awaiting-bootstrap", "{ci_report}");
    assert_eq!(ci_report["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        ci_report["packages"],
        json!([{ "name": "demo-core", "version": "0.7.0", "via": "cargo", "note": null }])
    );
    assert_eq!(world.token_calls(), ["demo-core trust3d"]);
    assert_eq!(count(&world.github, "POST").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 0);
    assert_eq!(world.tools.read("github-output"), "staged=true\n");
    assert_eq!(
        world.tools.read("github-summary.md"),
        indoc! {"
            ### Release staged — awaiting first-publish bootstrap

            Mutable draft Release staged at HEAD with all built assets and eligible existing crates published via OIDC; no tag created.

            - Draft Release: https://github.com/acme/demo/releases/tag/v0.7.0

            | Crate | Status |
            |:--|:--|
            | `demo-core` | published `0.7.0` via OIDC |
            | `demo-cli` | missing from crates.io |

            Run locally on the default branch to create the missing crates, register OIDC trusted publishing, and publish the staged draft:

            ```sh
            verctl release bootstrap
            ```
        "}
    );

    let local_output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let local_report = report(&local_output);
    assert_eq!(local_report["outcome"], "released", "{local_report}");
    assert_eq!(
        local_report["trust"],
        json!([{ "name": "demo-cli", "state": "added" }])
    );
    assert_eq!(
        world.token_calls(),
        ["demo-cli r3gistry", "demo-core trust3d"]
    );
    assert_eq!(count(&world.api, "POST").await, 1);
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "POST").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 1);
}
