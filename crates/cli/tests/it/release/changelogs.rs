use std::path::{Path, PathBuf};

use indoc::{formatdoc, indoc};
use verctl::config::Config;
use verctl::driver::{Driver, Format};
use verctl::fragment::{Bump, Fragment, FragmentMeta, PackageBump};
use verctl::prepare::PlanEntry;
use verctl::{fragment, release};
use wiremock::matchers::path;

use crate::common;
use crate::common::{SnapshotScope, Suite, TestRepo};

#[test]
fn contributing_fragments_skip_unused() {
    let used = Fragment {
        path: PathBuf::from("used.md"),
        packages: vec![PackageBump {
            name: "demo".into(),
            bump: Bump::Patch,
            breaking: false,
            prerelease: None,
        }],
        summary: "used".into(),
        group: None,
        meta: FragmentMeta::default(),
    };
    let unused = Fragment {
        path: PathBuf::from("skip.md"),
        packages: vec![PackageBump {
            name: "other".into(),
            bump: Bump::Patch,
            breaking: false,
            prerelease: None,
        }],
        summary: "skip".into(),
        group: None,
        meta: FragmentMeta::default(),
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
            prerelease: None,
        }],
        summary: "gone".into(),
        group: None,
        meta: FragmentMeta::default(),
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
        .args(["bump", "--no-pr"])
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

            ## a 1.0.1 - 2026-12-05

            - Two crates.
        "}
    );
    assert_eq!(
        root.read("crates/b/CHANGELOG.md"),
        indoc! {"
            # Changelog

            ## b 2.1.0 - 2026-12-05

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
    assert_eq!(release::pr_body("").unwrap(), "Prepared by verctl.");
    let notes = indoc! {"
        ## demo 1.0.1

        - Patch.
    "};
    assert_eq!(release::pr_body(notes).unwrap(), notes.trim());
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
    assert_eq!(release::pr_body(&notes).unwrap(), notes);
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
    let body = release::pr_body(&notes).unwrap();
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
    let body = release::pr_body(&notes).unwrap();
    assert_eq!(kept_before_note(&body), "- one");
}

#[test]
fn pr_body_cut_keeps_whole_multibyte_characters() {
    let notes = sections(2_000, "日本語のメモ 🦀 é ü, written at some length");
    assert!(notes.chars().count() > release::PR_BODY_LIMIT);
    let body = release::pr_body(&notes).unwrap();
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
    let body = release::pr_body(&notes).unwrap();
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
    let body = release::pr_body(&notes).unwrap();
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
        .args(["bump", "--no-pr"])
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

            ## demo 1.0.1 - 2026-12-05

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
        .args(["bump", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _guard = SnapshotScope::new()
        .literal(&direct, "<direct>")
        .literal(&direct[..7], "<short>")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(repo.root().read("CHANGELOG.md"), @"
    # Changelog

    ## demo [1.0.1](https://github.com/acme/demo/compare/v1.0.0...v1.0.1) - 2026-12-05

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
        .args(["bump", "--no-pr"])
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
