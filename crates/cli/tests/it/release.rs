//! Fragment consumption, changelog writing, and Version PR notes, including
//! pull request and commit links.

mod auto_merge;
mod changelogs;
mod groups;
mod links;
mod pr_body_budget;
mod version_pr;

use std::collections::{BTreeMap, BTreeSet};
use std::iter;
use std::path::PathBuf;

use indoc::{formatdoc, indoc};
use verctl::changelog::VersionPrSection;
use verctl::config::Config;
use verctl::driver::{Driver, Format};
use verctl::fragment;
use verctl::fragment::Bump;
use verctl::prepare::PlanEntry;
use verctl::release::{self, FragmentOrigin, ReleaseArtifacts};

use crate::common;
use crate::common::{SnapshotScope, Suite, TestRepo};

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

#[test]
fn structured_pr_body_renders_table_callouts_details_and_neutralizes_closes() {
    let plan = vec![
        PlanEntry {
            name: "core".into(),
            from: "0.8.0-rc.2".into(),
            to: "0.8.0".into(),
            bump: Bump::Minor,
            path: PathBuf::from("crates/core/Cargo.toml"),
            driver: Driver::Path {
                format: Format::Toml,
                keys: vec!["package.version".into()],
                after: None,
            },
        },
        PlanEntry {
            name: "cli".into(),
            from: "0.4.0".into(),
            to: "0.4.1".into(),
            bump: Bump::Patch,
            path: PathBuf::from("crates/cli/Cargo.toml"),
            driver: Driver::Path {
                format: Format::Toml,
                keys: vec!["package.version".into()],
                after: None,
            },
        },
    ];
    let frag_a = fragment::parse_str(
        indoc! {"
            ---
            core: patch!
            _:
              scope: api
              highlight: true
            ---

            Fixes #42 and closes #99.
        "},
        ".changeset/break.md",
    )
    .expect("frag a");
    let frag_b = fragment::parse_str(
        indoc! {"
            ---
            cli: patch
            _:
              kind: fix
            ---

            Resolves: #7 in CLI help.
        "},
        ".changeset/cli-fix.md",
    )
    .expect("frag b");
    let empty_urls = BTreeMap::new();
    let options = release::SectionOptions {
        date: Some("2026-12-05"),
        compare_urls: &empty_urls,
        summary: None,
        template: None,
    };
    let rendered = release::render_release_notes(
        &plan,
        &[frag_a, frag_b],
        &FragmentOrigin::default(),
        &BTreeMap::new(),
        &options,
    )
    .expect("render");
    let body =
        release::structured_pr_body(&rendered, &plan, &["core".to_owned()], None).expect("body");
    let _guard = SnapshotScope::new()
        .description("structured multi-package Version PR body with promotion banner, callouts, collapsible details, and closing-keyword neutralization")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("release_structured_version_pr_body", body);
}

#[test]
fn github_release_notes_shifts_headings_adds_verification_and_compare_url() {
    let suite = Suite::new("release-github-notes-template");
    let root = suite.scenario("notes");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
            assets:
              linux-x64: {}
            packslip: {}
        "},
    );
    root.file(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## demo [0.10.0](https://github.com/acme/demo/compare/v0.9.0...v0.10.0) - 2026-12-05

            ### Added

            - Add structured templates.

            ### Breaking

            - Remove legacy flag.
        "},
    );
    let config = Config::load(&config_path).expect("config");
    let body = release::render_github_release_notes(
        &config,
        root.path(),
        &[("demo", "0.10.0")],
        ReleaseArtifacts::Packslip,
    )
    .expect("github release notes");
    let _guard = SnapshotScope::new()
        .description(
            "GitHub Release body with shifted headings, packslip verification notes, and compare URL",
        )
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("release_github_release_notes", body);
}

#[test]
fn supersedes_cycle_is_rejected() {
    let frag_a = fragment::parse_str(
        indoc! {"
            ---
            demo: patch
            _:
              supersedes:
                - b
            ---

            A.
        "},
        ".changeset/a.md",
    )
    .expect("a");
    let frag_b = fragment::parse_str(
        indoc! {"
            ---
            demo: patch
            _:
              supersedes:
                - a
            ---

            B.
        "},
        ".changeset/b.md",
    )
    .expect("b");
    let err = release::validate_supersedes_graph(&[frag_a, frag_b]).expect_err("cycle");
    assert_eq!(
        format!("{err:#}"),
        "fragment `_.supersedes` forms a cycle: a -> b -> a"
    );
}

#[test]
fn structured_pr_body_drops_details_when_over_budget_while_keeping_summary_and_marker() {
    let plan = demo_plan();
    let items = iter::repeat_n("- item.", 9_000)
        .collect::<Vec<_>>()
        .join("\n");
    let long_body = formatdoc! {"
        ## demo 1.0.1 - 2026-12-05

        {items}
    "};
    let rendered = release::RenderedRelease {
        changelog: long_body.clone(),
        sections: vec![VersionPrSection {
            name: "demo".into(),
            from: "1.0.0".into(),
            to: "1.0.1".into(),
            body: long_body,
        }],
        breaking: vec!["- Breaking note.".into()],
        breaking_packages: BTreeSet::from(["demo".to_owned()]),
        highlights: vec!["- Highlight note.".into()],
        rollup: None,
    };
    let body =
        release::structured_pr_body(&rendered, &plan, &["demo".to_owned()], None).expect("body");
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    let _guard = SnapshotScope::new()
        .description(
            "Stage-2 truncated structured Version PR body keeping bump table, callouts, and promotion marker",
        )
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("release_structured_version_pr_truncated", body);
}

#[test]
fn structured_pr_body_single_package_omits_duplicate_breaking_callout() {
    let plan = demo_plan();
    let feat = fragment::parse_str(
        indoc! {"
            ---
            demo: minor
            _:
              kind: feat
              scope: templates
              highlight: true
            ---

            Compile built-in templates with Askama.
        "},
        ".changeset/askama.md",
    )
    .expect("feat");
    let breaking = fragment::parse_str(
        indoc! {"
            ---
            demo: patch!
            _:
              scope: cli
              migration: |
                Replace `ver version` with `ver bump`.
            ---

            Rename `ver version` to `ver bump`.
        "},
        ".changeset/rename.md",
    )
    .expect("breaking");
    let empty_urls = BTreeMap::new();
    let options = release::SectionOptions {
        date: Some("2026-12-05"),
        compare_urls: &empty_urls,
        summary: None,
        template: None,
    };
    let rendered = release::render_release_notes(
        &plan,
        &[feat, breaking],
        &FragmentOrigin::default(),
        &BTreeMap::new(),
        &options,
    )
    .expect("render");
    let body = release::structured_pr_body(&rendered, &plan, &[], None).expect("body");
    let _guard = SnapshotScope::new()
        .description("single-package Version PR renders Highlights at top and keeps Breaking inline without duplication")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("release_structured_version_pr_single_package", body);
}

#[test]
fn structured_pr_body_renders_collapsible_rollup_audit_when_filtered() {
    let plan = [PlanEntry {
        name: "demo".into(),
        from: "0.10.0-rc.2".into(),
        to: "0.10.0".into(),
        bump: Bump::None,
        path: PathBuf::from("Cargo.toml"),
        driver: Driver::Path {
            format: Format::Toml,
            keys: vec!["package.version".into()],
            after: None,
        },
    }];
    let add_foo = fragment::parse_str(
        indoc! {"
            ---
            demo: minor-rc
            _:
              kind: feat
            ---

            Add Foo API.
        "},
        ".changeset/add-foo.md",
    )
    .expect("add_foo");
    let debug_rc = fragment::parse_str(
        indoc! {"
            ---
            demo: patch
            _:
              kind: fix
              prerelease_only: true
            ---

            Temporary RC debug output.
        "},
        ".changeset/rc-debug.md",
    )
    .expect("debug_rc");
    let rename_foo = fragment::parse_str(
        indoc! {r#"
            ---
            demo: patch
            _:
              kind: feat
              supersedes:
                - add-foo
              stable_summary: "Add Bar API"
            ---

            Rename Foo to Bar.
        "#},
        ".changeset/rename-foo.md",
    )
    .expect("rename_foo");
    let empty_urls = BTreeMap::new();
    let options = release::SectionOptions {
        date: Some("2026-12-05"),
        compare_urls: &empty_urls,
        summary: None,
        template: None,
    };
    let rendered = release::render_release_notes(
        &plan,
        &[add_foo, debug_rc, rename_foo],
        &FragmentOrigin::default(),
        &BTreeMap::new(),
        &options,
    )
    .expect("render");
    let body =
        release::structured_pr_body(&rendered, &plan, &["demo".to_owned()], None).expect("body");
    let _guard = SnapshotScope::new()
        .description("promotion Version PR shows collapsible rollup audit when fragments were superseded or omitted")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("release_structured_version_pr_rollup_audit", body);
}

#[test]
fn structured_pr_body_stage_three_truncates_oversized_callouts_under_limit() {
    let plan = demo_plan();
    let huge_breaking = iter::repeat_n("- Breaking API change across module.", 2_500)
        .map(str::to_owned)
        .collect();
    let rendered = release::RenderedRelease {
        changelog: String::new(),
        sections: Vec::new(),
        breaking: huge_breaking,
        breaking_packages: BTreeSet::from(["demo".to_owned()]),
        highlights: Vec::new(),
        rollup: None,
    };
    let body =
        release::structured_pr_body(&rendered, &plan, &["demo".to_owned()], None).expect("body");
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    assert!(body.ends_with("<!-- verctl:promote:demo -->"));
}

#[test]
fn open_or_update_pr_returns_none_when_paths_unchanged() {
    let suite = Suite::new("release-open-pr-noop");
    let repo = TestRepo::init(suite.scenario("noop"));
    repo.file("README.md", "hello\n");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.commit("init");
    let version_pr = release::VersionPr {
        title: "chore(release): version packages".into(),
        message: "chore(release): version packages".into(),
        base: "main".into(),
    };
    let action = release::open_or_update_pr(
        repo.path(),
        "unused-token",
        &version_pr,
        &[repo.path().join("README.md")],
        indoc! {"
            ## demo 1.0.1

            - Patch.
        "},
    )
    .expect("noop");
    assert!(action.is_none());
}
