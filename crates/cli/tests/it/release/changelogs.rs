use std::path::PathBuf;

use indoc::indoc;
use verctl::config::Config;
use verctl::driver::{Driver, Format};
use verctl::fragment::{Bump, Fragment, FragmentMeta, PackageBump};
use verctl::prepare::PlanEntry;
use verctl::{fragment, release};

use crate::common;
use crate::common::Suite;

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
