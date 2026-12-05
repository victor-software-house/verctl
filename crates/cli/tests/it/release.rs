//! Fragment consumption, changelog writing, and Version PR notes, including
//! pull request and commit links.

use std::path::PathBuf;

use indoc::{formatdoc, indoc};
use serde_json::json;
use tokio::task;
use verctl::config::Config;
use verctl::driver::{Driver, Format};
use verctl::fragment::{self, Bump, Fragment, Group, PackageBump};
use verctl::prepare::PlanEntry;
use verctl::release;
use wiremock::matchers::{body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{self, Suite, TestRepo};

#[test]
fn contributing_fragments_skip_unused() {
    let used = Fragment {
        path: PathBuf::from("used.md"),
        packages: vec![PackageBump {
            name: "demo".into(),
            bump: Bump::Patch,
            breaking: false,
        }],
        summary: "used".into(),
        group: None,
    };
    let unused = Fragment {
        path: PathBuf::from("skip.md"),
        packages: vec![PackageBump {
            name: "other".into(),
            bump: Bump::Patch,
            breaking: false,
        }],
        summary: "skip".into(),
        group: None,
    };
    let plan = [PlanEntry {
        name: "demo".into(),
        from: "1.0.0".into(),
        to: "1.0.1".into(),
        bump: Bump::Patch,
        path: PathBuf::from("Cargo.toml"),
        driver: Driver::Path {
            format: Format::Toml,
            keys: vec!["package.version".into()],
            after: None,
        },
    }];
    let fragments = [used, unused];
    let hits = release::contributing_fragments(&plan, &fragments);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].summary, "used");
}

#[test]
fn consume_fragments_deletes_the_files() {
    let suite = Suite::new("release-consume-fragments");
    let root = suite.scenario("consume");
    let path = root.file("gone.md", "x");
    let fragment = Fragment {
        path: path.clone(),
        packages: vec![PackageBump {
            name: "demo".into(),
            bump: Bump::Patch,
            breaking: false,
        }],
        summary: "gone".into(),
        group: None,
    };
    release::consume_fragments(&[fragment]).unwrap();
    assert!(!path.exists());
}

#[test]
fn prepend_changelog_creates_and_inserts() {
    let suite = Suite::new("release-prepend-changelog");
    let root = suite.scenario("prepend");
    let path = root.path().join("CHANGELOG.md");
    release::prepend_changelog(
        &path,
        indoc! {"
            ## demo 1.0.1

            - first

        "},
    )
    .unwrap();
    let first = root.read("CHANGELOG.md");
    assert!(
        first.starts_with(indoc! {"
            # Changelog

            ## demo 1.0.1
        "}),
        "{first}"
    );
    release::prepend_changelog(
        &path,
        indoc! {"
            ## demo 1.0.2

            - second

        "},
    )
    .unwrap();
    let next = root.read("CHANGELOG.md");
    assert!(next.contains("## demo 1.0.2"), "{next}");
    assert!(
        next.find("1.0.2").unwrap() < next.find("1.0.1").unwrap(),
        "{next}"
    );
}

#[test]
fn write_changelogs_renders_fragment_summaries() {
    let suite = Suite::new("release-write-changelogs");
    let root = suite.scenario("render");
    let frag_path = root.path().join("note.md");
    let fragment = fragment::parse_str(
        indoc! {"
            ---
            demo: patch
            ---

            Local prepare writes versions.
        "},
        &frag_path,
    )
    .unwrap();
    let plan = [PlanEntry {
        name: "demo".into(),
        from: "1.0.0".into(),
        to: "1.0.1".into(),
        bump: Bump::Patch,
        path: root.path().join("Cargo.toml"),
        driver: Driver::Path {
            format: Format::Toml,
            keys: vec!["package.version".into()],
            after: None,
        },
    }];
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let config = Config::load(&config_path).unwrap();
    release::write_changelogs(&config, root.path(), &plan, &[fragment]).unwrap();
    let body = root.read("CHANGELOG.md");
    assert_eq!(
        body,
        indoc! {"
            # Changelog

            ## demo 1.0.1

            - Local prepare writes versions.
        "}
    );
}

#[test]
fn each_package_gets_its_own_changelog() {
    let suite = Suite::new("release-per-package-changelog");
    let root = suite.scenario("multi");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: a
                path: crates/a/Cargo.toml
              - name: b
                path: crates/b/Cargo.toml
        "},
    );
    root.file(
        "crates/a/Cargo.toml",
        indoc! {r#"
            [package]
            name = "a"
            version = "1.0.0"
        "#},
    );
    root.file(
        "crates/b/Cargo.toml",
        indoc! {r#"
            [package]
            name = "b"
            version = "2.0.0"
        "#},
    );
    root.file(
        ".changeset/both.md",
        indoc! {"
            ---
            a: patch
            b: minor
            ---

            Two crates.
        "},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .args(["version", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        root.read("crates/a/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## a 1.0.1

            - Two crates.
        "}
    );
    assert_eq!(
        root.read("crates/b/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## b 2.1.0

            - Two crates.
        "}
    );
}

#[test]
fn notes_for_reads_each_package_changelog() {
    let suite = Suite::new("release-notes-for");
    let root = suite.scenario("notes");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: a
                path: crates/a/Cargo.toml
              - name: b
                path: crates/b/Cargo.toml
        "},
    );
    root.file(
        "crates/a/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## a 1.0.1

            - First crate.

            ## a 1.0.0

            - Birth.
        "},
    );
    root.file(
        "crates/b/CHANGELOG.md",
        indoc! {"
            # Changelog

            ## b 2.1.0

            - Second crate.
        "},
    );
    let config = Config::load(&config_path).unwrap();
    let notes = release::notes_for(&config, root.path(), [("a", "1.0.1"), ("b", "2.1.0")]);
    assert_eq!(
        notes,
        indoc! {"
            ## a 1.0.1

            - First crate.


            ## b 2.1.0

            - Second crate.
        "}
    );
}

#[test]
fn missing_changelog_section_fails_closed() {
    let suite = Suite::new("release-missing-changelog");
    let root = suite.scenario("missing");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    let config = Config::load(&config_path).unwrap();
    let err =
        release::require_changelog_versions(&config, root.path(), [("demo", "1.0.1")]).unwrap_err();
    assert!(format!("{err:#}").contains("demo@1.0.1"), "{err:#}");
}

#[test]
fn pr_body_is_the_changelog() {
    assert_eq!(release::pr_body(""), "Prepared by verctl.");
    let notes = indoc! {"
        ## demo 1.0.1

        - Patch.
    "};
    assert_eq!(release::pr_body(notes), notes.trim());
}

const CUT_NOTE_END: &str = "in this pull request's diff.";

fn sections(count: usize, entry: &str) -> String {
    (1..=count)
        .map(|n| {
            formatdoc! {"
                ## demo 1.0.{n}

                - {entry}
            "}
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn kept_before_note(body: &str) -> &str {
    let nl = '\n';
    let separator = format!("{nl}{nl}");
    let Some((kept, note)) = body.rsplit_once(&separator) else {
        panic!("a cut body ends with the note, got: {body}");
    };
    assert!(note.ends_with(CUT_NOTE_END), "{note}");
    kept
}

#[test]
fn pr_body_at_the_limit_is_unchanged() {
    let heading = "## demo 1.0.1 ";
    let pad = release::PR_BODY_LIMIT - heading.chars().count();
    let notes = format!("{heading}{}", "é".repeat(pad));
    assert_eq!(notes.chars().count(), release::PR_BODY_LIMIT);
    assert_eq!(release::pr_body(&notes), notes);
}

#[test]
fn pr_body_over_the_limit_keeps_the_bullets_that_fit() {
    let bullets = (1..=2_000)
        .map(|n| format!("- change {n}, written at some length"))
        .collect::<Vec<_>>()
        .join("\n");
    let notes = formatdoc! {"
        ## demo 1.0.1

        ### Patch Changes

        {bullets}
    "};
    assert!(notes.chars().count() > release::PR_BODY_LIMIT);
    let body = release::pr_body(&notes);
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    let kept = kept_before_note(&body);
    let expected_prefix = indoc! {"
        ## demo 1.0.1

        ### Patch Changes

        - change 1,"};
    assert!(kept.starts_with(expected_prefix), "{kept}");
    assert!(notes.starts_with(kept));
    assert!(
        notes[kept.len()..]
            .strip_prefix('\n')
            .is_some_and(|rest| rest.starts_with("- change "))
    );
    assert!(kept.chars().count() > release::PR_BODY_LIMIT - 200);
}

#[test]
fn pr_body_cut_drops_a_heading_left_at_the_end() {
    let notes = format!(
        "{}{}",
        indoc! {"
            - one

            ### Late heading

            - "},
        "a".repeat(release::PR_BODY_LIMIT)
    );
    let body = release::pr_body(&notes);
    assert_eq!(kept_before_note(&body), "- one");
}

#[test]
fn pr_body_cut_keeps_whole_multibyte_characters() {
    let notes = sections(2_000, "日本語のメモ 🦀 é ü, written at some length");
    assert!(notes.chars().count() > release::PR_BODY_LIMIT);
    let body = release::pr_body(&notes);
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    let kept = kept_before_note(&body);
    assert!(notes.starts_with(kept));
    assert!(kept.ends_with("written at some length"));
}

#[test]
fn pr_body_cut_never_lands_inside_a_fenced_code_block() {
    let code = formatdoc! {"
        # not a heading
        let kept = false;
    "}
    .repeat(release::PR_BODY_LIMIT / 20);
    let notes = formatdoc! {"
        ## demo 1.0.2

        - Patch.

        ## demo 1.0.1

        ```
        {code}```
    "};
    let body = release::pr_body(&notes);
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    assert_eq!(
        kept_before_note(&body),
        indoc! {"
            ## demo 1.0.2

            - Patch."}
    );
}

#[test]
fn pr_body_with_no_safe_cut_is_only_the_note() {
    let notes = "a".repeat(release::PR_BODY_LIMIT + 1);
    let body = release::pr_body(&notes);
    assert!(body.starts_with("The rest of the changelog"), "{body}");
    assert!(body.ends_with(CUT_NOTE_END), "{body}");
}

#[test]
fn named_or_bare_heading_covers_the_version() {
    assert!(
        release::changelog_section_for(
            indoc! {"
                # Changelog

                ## demo 1.0.1

                - x
            "},
            "demo",
            "1.0.1",
        )
        .is_some()
    );
    assert!(
        release::changelog_section_for(
            indoc! {"
                # Changelog

                ## 1.0.1

                - x
            "},
            "demo",
            "1.0.1",
        )
        .is_some()
    );
    assert!(
        release::changelog_section_for(
            indoc! {"
                # Changelog

                ## demo 1.0.0

                - x
            "},
            "demo",
            "1.0.1",
        )
        .is_none()
    );
}

#[test]
fn local_prepare_writes_changelog_and_consumes() {
    let suite = Suite::new("release-local-prepare");
    let root = suite.scenario("local");
    let _ = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    let frag = root.file(
        ".changeset/bump.md",
        indoc! {"
            ---
            demo: patch
            ---

            Patch.
        "},
    );
    let output = common::verctl()
        .current_dir(root.path())
        .args(["version", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !frag.exists(),
        "version consumes fragments after writing CHANGELOG"
    );
    assert_eq!(
        root.read("CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## demo 1.0.1

            - Patch.
        "}
    );
}

/// A squash-merged fragment links its pull request, and one pushed straight
/// to the branch links its commit.
#[test]
fn prepare_links_the_pull_request_or_commit_that_added_each_fragment() {
    let suite = Suite::new("release-changelog-links");
    let repo = TestRepo::init(suite.scenario("links"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    repo.file(
        ".changeset/parser.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix the parser
        "},
    );
    repo.commit("fix: the parser (#12)");
    repo.file(
        ".changeset/direct.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix the reader
        "},
    );
    let direct = repo.commit("fix: the reader");
    let output = common::verctl()
        .current_dir(repo.path())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args(["version", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = repo
        .root()
        .read("CHANGELOG.md")
        .replace(&direct, "<direct>")
        .replace(&direct[..7], "<short>");
    insta::assert_snapshot!(log, @"
    # Changelog

    ## demo 1.0.1

    - Fix the reader ([`<short>`](https://github.com/acme/demo/commit/<direct>)).
    - Fix the parser ([#12](https://github.com/acme/demo/pull/12)).
    ");
}

#[test]
fn changelog_links_honor_github_server_url() {
    let suite = Suite::new("release-changelog-server-url");
    let repo = TestRepo::init(suite.scenario("server-url"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.example.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    repo.file(
        ".changeset/parser.md",
        indoc! {"
            ---
            demo: patch
            ---

            Fix the parser
        "},
    );
    repo.commit("fix: the parser (#12)");
    let output = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_SERVER_URL", "https://github.example.com/")
        .args(["version", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = repo.root().read("CHANGELOG.md");
    assert!(
        log.contains("- Fix the parser ([#12](https://github.example.com/acme/demo/pull/12))."),
        "{log}"
    );
}

/// With no `GITHUB_REF_NAME`, no `VERCTL_DEFAULT_BRANCH`, and no
/// `origin/HEAD`, `version --pr` fails before it writes anything instead of
/// opening the Version PR against `main`.
#[test]
fn prepare_pr_without_a_known_base_fails_before_writing() {
    let suite = Suite::new("release-pr-unknown-base");
    let repo = TestRepo::init(common::demo_root(&suite));
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("chore: start");
    let output = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_TOKEN", "unused")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_REF_NAME")
        .env_remove("VERCTL_DEFAULT_BRANCH")
        .args(["version", "--pr"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    insta::assert_snapshot!(stderr, @"
    ver: cannot tell which branch the Version PR targets: set VERCTL_DEFAULT_BRANCH,
    or run `git remote set-head origin --auto`
    ");
    assert!(
        repo.root().exists(".changeset/bump.md"),
        "the fragment stays"
    );
    assert_eq!(
        repo.root().read("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#}
    );
}

fn demo_plan() -> [PlanEntry; 1] {
    [PlanEntry {
        name: "demo".into(),
        from: "1.0.0".into(),
        to: "1.0.1".into(),
        bump: Bump::Patch,
        path: PathBuf::from("Cargo.toml"),
        driver: Driver::Path {
            format: Format::Toml,
            keys: vec!["package.version".into()],
            after: None,
        },
    }]
}

fn demo_fragment(summary: &str, group: Option<Group>) -> Fragment {
    Fragment {
        path: PathBuf::from(format!("{summary}.md")),
        packages: vec![PackageBump {
            name: "demo".into(),
            bump: Bump::Patch,
            breaking: false,
        }],
        summary: summary.into(),
        group,
    }
}

/// A fragment with a second paragraph, a list, and a code fence stays one
/// entry. Its wrapped first paragraph takes the period after its last line.
/// Later lines are indented under the bullet and blank lines stay blank. The
/// next fragment starts the next item of the same list.
///
/// The fixtures are a recorded fragment and the section it renders.
#[test]
fn a_multi_paragraph_fragment_stays_inside_its_entry() {
    let fragment = fragment::parse_str(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/testdata/changelog/multi-paragraph.fragment.md"
        )),
        "multi-paragraph.md",
    )
    .unwrap();
    let fragments = [fragment, demo_fragment("Second", None)];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/testdata/changelog/multi-paragraph.section.md"
        ))
    );
}

#[test]
fn a_section_with_no_group_stays_flat() {
    let fragments = [demo_fragment("First", None), demo_fragment("Second", None)];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        indoc! {"
            ## demo 1.0.1

            - First.
            - Second.

        "}
    );
}

#[test]
fn an_ungrouped_fragment_lands_in_the_default_group() {
    let fragments = [
        demo_fragment("Fix the parser", Some(Group::Fixed)),
        demo_fragment("Rename a flag", None),
        demo_fragment("Add a verb", Some(Group::Added)),
    ];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        indoc! {"
            ## demo 1.0.1

            ### Added

            - Add a verb.

            ### Changed

            - Rename a flag.

            ### Fixed

            - Fix the parser.

        "}
    );
}

#[test]
fn a_patch_bang_entry_comes_first_under_breaking() {
    let mut breaking = demo_fragment("Replace a public field", None);
    breaking.packages[0].breaking = true;
    let fragments = [breaking, demo_fragment("Fix the parser", None)];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        indoc! {"
            ## demo 1.0.1

            ### Breaking

            - Replace a public field.

            ### Changed

            - Fix the parser.

        "}
    );
}

/// The mark belongs to one package of the fragment, so the other package's
/// section renders the same entry as a plain one.
#[test]
fn a_patch_bang_entry_is_breaking_only_in_its_package() {
    let [demo] = demo_plan();
    let core = PlanEntry {
        name: "demo-core".into(),
        ..demo.clone()
    };
    let cli = PlanEntry {
        name: "demo-cli".into(),
        ..demo
    };
    let fragment = Fragment {
        path: PathBuf::from("split.md"),
        packages: vec![
            PackageBump {
                name: "demo-core".into(),
                bump: Bump::Patch,
                breaking: true,
            },
            PackageBump {
                name: "demo-cli".into(),
                bump: Bump::Patch,
                breaking: false,
            },
        ],
        summary: "Split the config type".into(),
        group: None,
    };
    assert_eq!(
        release::changelog_sections(&[core, cli], &[fragment]).unwrap(),
        indoc! {"
            ## demo-core 1.0.1

            ### Breaking

            - Split the config type.

            ## demo-cli 1.0.1

            - Split the config type.

        "}
    );
}

#[tokio::test]
async fn version_pr_closes_stale_open_pr_with_release_commit_comment() {
    let suite = Suite::new("release-close-stale-pr");
    let root = suite.scenario("stale");
    common::write_demo_package(&root);
    common::on_default_branch(&root);
    let head = common::git(root.path(), &["rev-parse", "HEAD"]);
    let pr_url = "https://github.com/acme/demo/pull/42";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": pr_url,
            "locked": false,
            "head": {
                "ref": "verctl/release/main",
                "sha": "0000000000000000000000000000000000000001",
                "repo": {
                    "id": 2,
                    "name": "demo",
                    "full_name": "acme/demo",
                    "url": "https://api.github.com/repos/acme/demo"
                }
            },
            "base": {
                "ref": "main",
                "sha": head
            }
        }])))
        .expect(1)
        .mount(&server)
        .await;
    let expected_comment =
        format!("Closing this Version PR: no pending fragments remain on `main` at {head}.");
    Mock::given(method("POST"))
        .and(path("/repos/acme/demo/issues/42/comments"))
        .and(body_partial_json(json!({ "body": expected_comment })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 99 })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/demo/pulls/42"))
        .and(body_partial_json(json!({ "state": "closed" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 42,
            "state": "closed",
            "html_url": pr_url
        })))
        .expect(1)
        .mount(&server)
        .await;

    let uri = server.uri();
    let dir = root.path().to_path_buf();
    let output = task::spawn_blocking(move || {
        common::verctl()
            .current_dir(&dir)
            .env("GITHUB_REPOSITORY", "acme/demo")
            .env("GITHUB_TOKEN", "test-token")
            .env("GITHUB_API_URL", &uri)
            .env_remove("GITHUB_REF_NAME")
            .env("VERCTL_DEFAULT_BRANCH", "main")
            .args(["version", "--pr", "--format", "json"])
            .output()
            .expect("spawn")
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(value["closed_pr"], pr_url);
    assert!(value["pr"].is_null(), "{value}");
}

#[tokio::test]
async fn version_pr_noops_when_no_stale_pr_is_open() {
    let suite = Suite::new("release-no-stale-pr");
    let root = suite.scenario("noop");
    common::write_demo_package(&root);
    common::on_default_branch(&root);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;

    let uri = server.uri();
    let dir = root.path().to_path_buf();
    let output = task::spawn_blocking(move || {
        common::verctl()
            .current_dir(&dir)
            .env("GITHUB_REPOSITORY", "acme/demo")
            .env("GITHUB_TOKEN", "test-token")
            .env("GITHUB_API_URL", &uri)
            .env_remove("GITHUB_REF_NAME")
            .env("VERCTL_DEFAULT_BRANCH", "main")
            .args(["version", "--pr", "--format", "json"])
            .output()
            .expect("spawn")
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(value["pr"], "no-op");
    assert!(value.get("closed_pr").is_none(), "{value}");
}

#[tokio::test]
async fn version_pr_does_not_close_pr_based_on_newer_commit() {
    let suite = Suite::new("release-keep-newer-pr");
    let root = suite.scenario("newer");
    common::write_demo_package(&root);
    common::on_default_branch(&root);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/demo/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:verctl/release/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": 1,
            "number": 42,
            "url": "https://api.github.com/repos/acme/demo/pulls/42",
            "html_url": "https://github.com/acme/demo/pull/42",
            "locked": false,
            "head": {
                "ref": "verctl/release/main",
                "sha": "0000000000000000000000000000000000000001",
                "repo": {
                    "id": 2,
                    "name": "demo",
                    "full_name": "acme/demo",
                    "url": "https://api.github.com/repos/acme/demo"
                }
            },
            "base": {
                "ref": "main",
                "sha": "ffffffffffffffffffffffffffffffffffffffff"
            }
        }])))
        .expect(1)
        .mount(&server)
        .await;

    let uri = server.uri();
    let dir = root.path().to_path_buf();
    let output = task::spawn_blocking(move || {
        common::verctl()
            .current_dir(&dir)
            .env("GITHUB_REPOSITORY", "acme/demo")
            .env("GITHUB_TOKEN", "test-token")
            .env("GITHUB_API_URL", &uri)
            .env_remove("GITHUB_REF_NAME")
            .env("VERCTL_DEFAULT_BRANCH", "main")
            .args(["version", "--pr", "--format", "json"])
            .output()
            .expect("spawn")
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(value["pr"], "no-op");
    assert!(value.get("closed_pr").is_none(), "{value}");
}

#[test]
fn version_pr_noops_with_token_when_no_github_remote() {
    let suite = Suite::new("release-no-remote-pr");
    let root = suite.scenario("local");
    common::write_demo_package(&root);
    let output = common::verctl()
        .current_dir(root.path())
        .env("GITHUB_TOKEN", "test-token")
        .env_remove("GITHUB_REPOSITORY")
        .env_remove("GITHUB_REF_NAME")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .args(["version", "--pr", "--format", "json"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(value["pr"], "no-op");
    assert!(value.get("closed_pr").is_none(), "{value}");
}
