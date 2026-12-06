use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request, ResponseTemplate};

use super::{
    BOTH, OWNER_TOKEN, World, accepts, assert_only_reads, base, bootstrap, count,
    draft_release_json, entries, entry, gh_not_found, index_after_publish, known_on_crates_io,
    live_on_crates_io, newest_version, pending_on_crates_io, published_release_json, release,
    report, workspace,
};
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
fn link_member_dep(root: &Root<'_>, member: &str, dep: &str) {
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
async fn staged_release(world: &World<'_>, tag: &str, head: &str) {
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

/// In a 3-tier workspace (`demo-core` existing -> `demo-mid` missing ->
/// `demo-top` existing `trustpub_only`), CI `--stage-missing` publishes only
/// `demo-core`, local `bootstrap` creates and trusts `demo-mid` while
/// deferring `demo-top`, and a CI rerun publishes `demo-top` and finalizes the
/// tag.
#[tokio::test]
async fn stage_missing_skips_existing_dependents_of_missing_crate_in_three_tier_dag() {
    let suite = Suite::new("first-publish-stage-missing-three-tier-dag");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-mid", "demo-top"]);
    link_member_dep(world.root(), "demo-mid", "demo-core");
    link_member_dep(world.root(), "demo-top", "demo-mid");
    let head = world.commit("feat: insert missing demo-mid between existing crates");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    known_on_crates_io(&world, "demo-core", "0.7.0").await;
    pending_on_crates_io(&world, "demo-mid", "0.7.0").await;
    known_on_crates_io(&world, "demo-top", "0.7.0").await;
    for name in ["demo-core", "demo-top"] {
        entries(
            &world.api,
            name,
            vec![entry("acme", "demo", "release.yml", 1)],
        )
        .await;
    }
    entries(&world.api, "demo-mid", Vec::new()).await;
    accepts(&world.api, "demo-mid").await;
    staged_release(&world, "v0.7.0", &head).await;

    let ci_env = [
        ("CI", "true"),
        ("GITHUB_ACTIONS", "true"),
        ("GITHUB_TOKEN", "gh-token"),
        ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
        ("VERCTL_STAGE_MISSING", "true"),
    ];
    let report_one = report(&release(&world, &ci_env, &[]));
    assert_eq!(report_one["outcome"], "awaiting-bootstrap", "{report_one}");
    assert_eq!(report_one["awaiting_bootstrap"], json!(["demo-mid"]));
    assert_eq!(world.token_calls(), ["demo-core trust3d"]);
    assert_eq!(count(&world.github, "PATCH").await, 0);

    let report_two = report(&bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    ));
    assert_eq!(report_two["outcome"], "deferred-to-oidc", "{report_two}");
    assert_eq!(
        report_two["trust"],
        json!([{ "name": "demo-mid", "state": "added" }])
    );
    assert_eq!(
        world.token_calls(),
        ["demo-core trust3d", "demo-mid r3gistry"]
    );
    assert_eq!(count(&world.api, "PATCH").await, 1);
    assert_eq!(count(&world.github, "PATCH").await, 0);

    Mock::given(method("GET"))
        .and(path("/crates/demo-mid"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .with_priority(5)
        .mount(&world.api)
        .await;

    let report_three = report(&release(&world, &ci_env, &[]));
    assert_eq!(report_three["outcome"], "released", "{report_three}");
    assert_eq!(
        world.token_calls(),
        ["demo-core trust3d", "demo-mid r3gistry", "demo-top trust3d"]
    );
    assert_eq!(count(&world.github, "PATCH").await, 1);
}

/// Running local `release bootstrap` before CI publishes an existing
/// `trustpub_only` prerequisite defers both the existing crate and its new
/// dependent without attempting `release trust` on the unpublished new crate.
#[tokio::test]
async fn bootstrap_before_ci_defers_new_dependent_without_trusting_it() {
    let suite = Suite::new("first-publish-bootstrap-before-ci-defers-new");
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
    staged_release(&world, "v0.7.0", &head).await;

    let output = bootstrap(
        &world,
        &[BOTH[0], BOTH[1], ("GITHUB_TOKEN", "gh-token")],
        &[],
    );
    let parsed = report(&output);
    assert_eq!(parsed["outcome"], "deferred-to-oidc", "{parsed}");
    assert_eq!(world.token_calls(), Vec::<String>::new());
    assert!(parsed.get("trust").is_none(), "{parsed}");
    for name in ["demo-core", "demo-cli"] {
        let row = parsed["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|pkg| pkg["name"] == name)
            .unwrap();
        assert_eq!(row["note"], "deferred to OIDC (trustpub_only)", "{row}");
    }
    assert_eq!(count(&world.api, "POST").await, 0);
    assert_eq!(count(&world.api, "PATCH").await, 0);
    assert_eq!(count(&world.github, "PATCH").await, 0);
}

/// `--stage-missing --dry-run` plans eligible OIDC prerequisite crates only
/// when `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set, omits missing crates, and
/// performs no writes.
#[tokio::test]
async fn stage_missing_dry_run_plans_eligible_oidc_prerequisites_only() {
    let suite = Suite::new("first-publish-stage-missing-dry-run");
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
    staged_release(&world, "v0.7.0", &head).await;

    let without_oidc = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--stage-missing", "--dry-run"],
    );
    let parsed_without = report(&without_oidc);
    assert_eq!(parsed_without["outcome"], "awaiting-bootstrap");
    assert_eq!(parsed_without["packages"], json!([]));
    assert_eq!(parsed_without["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed_without["releases"],
        json!(["would create draft v0.7.0"])
    );

    let with_oidc = release(
        &world,
        &[
            ("GITHUB_TOKEN", "gh-token"),
            ("VERCTL_TRUSTED_PUBLISHING_TOKEN", "trust3d"),
        ],
        &["--stage-missing", "--dry-run"],
    );
    let parsed_with = report(&with_oidc);
    assert_eq!(parsed_with["outcome"], "awaiting-bootstrap");
    assert_eq!(
        parsed_with["packages"],
        json!([{ "name": "demo-core", "version": "0.7.0", "via": "cargo", "note": null }])
    );
    assert_eq!(parsed_with["awaiting_bootstrap"], json!(["demo-cli"]));
    assert_eq!(
        parsed_with["releases"],
        json!(["would create draft v0.7.0"])
    );
    assert_only_reads(&world.github).await;
    assert_eq!(world.token_calls(), Vec::<String>::new());
}

/// `--new` and `--stage-missing` cannot both be enabled in one run.
#[tokio::test]
async fn stage_missing_and_new_cannot_be_combined() {
    let suite = Suite::new("first-publish-stage-missing-conflict");
    let world = World::new(&suite).await;
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let conflict = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--new", "--stage-missing"],
    );
    assert!(!conflict.status.success(), "{}", printed(&conflict));
    assert!(
        printed(&conflict).contains("--new and --stage-missing cannot be used together"),
        "{}",
        printed(&conflict)
    );
}

/// `--stage-missing` still fails hard without creating a draft when any proof
/// fails for a reason other than a crate missing from crates.io (such as an
/// existing crate lacking a declared owner).
#[tokio::test]
async fn stage_missing_still_fails_when_an_owner_proof_fails() {
    let suite = Suite::new("first-publish-stage-missing-owner-fails");
    let world = World::new(&suite).await;
    world.fake_cargo();
    workspace(world.root(), &["demo-core", "demo-cli"]);
    let _ = common::write_config(
        world.root(),
        indoc! {"
            owners: [any-victor]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let head = world.commit("chore: declare owners");
    common::git(
        world.repo(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    Mock::given(method("GET"))
        .and(path("/crates/demo-core/owners"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "users": [{
                "id": 1,
                "login": "someone-else",
                "kind": "user",
                "url": "https://github.com/someone-else",
                "name": null,
            }]
        })))
        .mount(&world.api)
        .await;
    Mock::given(method("GET"))
        .and(path("/crates/demo-core"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "crate": { "trustpub_only": true } })),
        )
        .mount(&world.api)
        .await;
    world.mark_live("demo-core");
    index_after_publish(&world, "demo-core", "0.6.0").await;
    newest_version(&world, "demo-core", "0.6.0").await;
    pending_on_crates_io(&world, "demo-cli", "0.7.0").await;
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

    let output = release(
        &world,
        &[("GITHUB_TOKEN", "gh-token")],
        &["--stage-missing"],
    );
    assert!(!output.status.success(), "{}", printed(&output));
    assert!(
        printed(&output).contains("lacks owner any-victor"),
        "{}",
        printed(&output)
    );
    assert_eq!(
        count(&world.github, "POST").await,
        0,
        "no draft should open"
    );
}
