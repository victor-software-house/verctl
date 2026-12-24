//! Lockfile parsing and comparison on real lockfiles. One is an excerpt of
//! ctl-core's `Cargo.lock` from its 0.7.0 Version PR. The others are the
//! `bun.lock`, `package-lock.json`, and `uv.lock` that bun, npm, and uv wrote
//! for a two-package workspace. Each has an old and a new copy, where `a` moves
//! from 1.0.0 to 1.1.0.

use std::path::Path;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl::config::Config;
use verctl::content::{self, Inputs};
use verctl::lockfile::{Change, Format, Kind, Lockfile, kind};
use verctl::versions;
use verctl_test_support::fixtures;

use crate::common::{self, Suite, TestRepo};

fn read(name: &str) -> String {
    fixtures!("lockfiles").read(name)
}

fn parse(format: Format, text: &str) -> Lockfile {
    Lockfile::parse(format, text).expect("parse")
}

fn member(label: &str, name: &str, from: &str, to: &str) -> Change {
    Change::Member {
        label: label.to_owned(),
        name: name.to_owned(),
        from: Some(from.to_owned()),
        to: Some(to.to_owned()),
    }
}

#[rstest]
#[case::cargo_lock("Cargo.lock", Some(Kind::Parsed(Format::Cargo)))]
#[case::bun_lock("web/bun.lock", Some(Kind::Parsed(Format::Bun)))]
#[case::package_lock("package-lock.json", Some(Kind::Parsed(Format::Npm)))]
#[case::npm_shrinkwrap("npm-shrinkwrap.json", Some(Kind::Parsed(Format::Npm)))]
#[case::uv_lock("uv.lock", Some(Kind::Parsed(Format::Uv)))]
#[case::pnpm_lock("pnpm-lock.yaml", Some(Kind::Unchanged))]
#[case::poetry_lock("poetry.lock", Some(Kind::Unchanged))]
#[case::pdm_lock("pdm.lock", Some(Kind::Unchanged))]
#[case::yarn_lock("yarn.lock", Some(Kind::Unreadable))]
#[case::bun_lockb("bun.lockb", Some(Kind::Unreadable))]
#[case::mise_lock("mise.lock", None)]
#[case::cargo_toml("Cargo.toml", None)]
fn a_file_name_decides_how_check_reads_a_lockfile(
    #[case] path: &str,
    #[case] expected: Option<Kind>,
) {
    assert_eq!(kind(Path::new(path)), expected, "{path}");
}

#[test]
fn cargo_members_are_the_packages_without_a_source() {
    let lock = parse(Format::Cargo, &read("ctl-core.after.Cargo.lock"));
    let members: Vec<&str> = lock.members().map(|entry| entry.name.as_str()).collect();
    assert_eq!(members, ["ctl-core", "ctl-layout", "ctl-term", "ctl-text"]);
    let anstyle = lock
        .entries()
        .find(|entry| entry.name == "anstyle")
        .expect("anstyle");
    assert!(!anstyle.member);
    assert_eq!(anstyle.version.as_deref(), Some("1.0.14"));
}

#[test]
fn ctl_core_moves_four_members_and_nothing_else() {
    let before = parse(Format::Cargo, &read("ctl-core.before.Cargo.lock"));
    let after = parse(Format::Cargo, &read("ctl-core.after.Cargo.lock"));
    assert_eq!(
        before.compare(&after),
        [
            member("ctl-core", "ctl-core", "0.6.28", "0.7.0"),
            member("ctl-layout", "ctl-layout", "0.6.28", "0.7.0"),
            member("ctl-term", "ctl-term", "0.6.28", "0.7.0"),
            member("ctl-text", "ctl-text", "0.6.28", "0.7.0"),
        ]
    );
}

#[test]
fn a_registry_package_that_moves_is_a_change() {
    let before = read("ctl-core.before.Cargo.lock");
    let after = read("ctl-core.after.Cargo.lock").replace(
        indoc! {r#"
            name = "anstyle"
            version = "1.0.14""#},
        indoc! {r#"
            name = "anstyle"
            version = "1.0.15""#},
    );
    let changes = parse(Format::Cargo, &before).compare(&parse(Format::Cargo, &after));
    assert!(
        changes.contains(&Change::Changed("anstyle".to_owned())),
        "{changes:?}"
    );
    assert_eq!(
        changes
            .iter()
            .filter(|change| !change.is_member_version())
            .count(),
        1,
        "{changes:?}"
    );
}

#[test]
fn a_member_reference_with_a_version_follows_the_member() {
    let pin = |text: String, version: &str| {
        text.replace(
            indoc! {r#"
                "ctl-text",
                 "insta","#},
            &formatdoc! {r#"
                "ctl-text {version}",
                 "insta","#},
        )
    };
    let before = pin(read("ctl-core.before.Cargo.lock"), "0.6.28");
    let after = pin(read("ctl-core.after.Cargo.lock"), "0.7.0");
    let changes = parse(Format::Cargo, &before).compare(&parse(Format::Cargo, &after));
    assert!(changes.iter().all(Change::is_member_version), "{changes:?}");
}

#[test]
fn an_added_package_and_a_changed_header_are_changes() {
    let before = read("ctl-core.before.Cargo.lock");
    let after = formatdoc! {r#"
            {header}
            [[package]]
            name = "serde"
            version = "1.0.228"
            source = "registry+https://github.com/rust-lang/crates.io-index"
        "#,
        header = before.replace("version = 4", "version = 3"),
    };
    let changes = parse(Format::Cargo, &before).compare(&parse(Format::Cargo, &after));
    assert_eq!(changes, [Change::Header, Change::Added("serde".to_owned())]);
}

#[test]
fn bun_records_a_member_by_its_workspace_path() {
    let before = parse(Format::Bun, &read("workspace.before.bun.lock"));
    let after = parse(Format::Bun, &read("workspace.after.bun.lock"));
    assert_eq!(
        before.compare(&after),
        [member("packages/a", "a", "1.0.0", "1.1.0")]
    );
    let members: Vec<&str> = after.members().map(|entry| entry.label.as_str()).collect();
    assert_eq!(members, [".", "packages/a", "packages/b"]);
}

#[test]
fn a_bun_package_that_moves_is_a_change() {
    let before = read("workspace.before.bun.lock");
    let after = before.replace("is-number@7.0.0", "is-number@7.0.1");
    let changes = parse(Format::Bun, &before).compare(&parse(Format::Bun, &after));
    assert_eq!(changes, [Change::Changed("is-number".to_owned())]);
}

/// A member renamed in the lock is a change, even at the same path.
#[test]
fn a_renamed_bun_member_is_a_change() {
    let before = read("workspace.before.bun.lock");
    let after = before.replace(r#""name": "a","#, r#""name": "renamed","#);
    assert_ne!(before, after);
    let changes = parse(Format::Bun, &before).compare(&parse(Format::Bun, &after));
    assert_eq!(changes, [Change::Changed("packages/a".to_owned())]);
}

#[test]
fn npm_records_a_member_by_its_folder() {
    let before = parse(Format::Npm, &read("workspace.before.package-lock.json"));
    let after = parse(Format::Npm, &read("workspace.after.package-lock.json"));
    assert_eq!(
        before.compare(&after),
        [member("packages/a", "a", "1.0.0", "1.1.0")]
    );
    let members: Vec<&str> = after.members().map(|entry| entry.label.as_str()).collect();
    assert_eq!(members, [".", "packages/a", "packages/b"]);
}

#[test]
fn an_npm_package_that_moves_is_a_change() {
    let before = read("workspace.before.package-lock.json");
    let after = before.replace(
        indoc! {r#"
            "version": "7.0.0",
                  "resolved""#},
        indoc! {r#"
            "version": "7.0.1",
                  "resolved""#},
    );
    assert_ne!(before, after);
    let changes = parse(Format::Npm, &before).compare(&parse(Format::Npm, &after));
    assert_eq!(
        changes,
        [Change::Changed("node_modules/is-number".to_owned())]
    );
}

#[test]
fn uv_members_are_the_editable_and_virtual_packages() {
    let before = parse(Format::Uv, &read("workspace.before.uv.lock"));
    let after = parse(Format::Uv, &read("workspace.after.uv.lock"));
    assert_eq!(before.compare(&after), [member("a", "a", "1.0.0", "1.1.0")]);
    let members: Vec<&str> = after.members().map(|entry| entry.name.as_str()).collect();
    assert_eq!(members, ["a", "b", "demo-root"]);
}

#[test]
fn a_uv_package_that_moves_is_a_change() {
    let before = read("workspace.before.uv.lock");
    let after = before.replace(
        indoc! {r#"
            name = "six"
            version = "1.16.0""#},
        indoc! {r#"
            name = "six"
            version = "1.17.0""#},
    );
    let changes = parse(Format::Uv, &before).compare(&parse(Format::Uv, &after));
    assert_eq!(changes, [Change::Changed("six".to_owned())]);
}

#[rstest]
#[case::cargo(Format::Cargo, "[[package]")]
#[case::bun(Format::Bun, "")]
#[case::npm(Format::Npm, "{")]
fn a_lockfile_that_does_not_parse_is_an_error(#[case] format: Format, #[case] input: &str) {
    let error = Lockfile::parse(format, input).unwrap_err();
    assert!(
        !format!("{error:#}").is_empty(),
        "parse error for {format:?} must explain the failure"
    );
}

const EXCLUDED_BENCH_FILES: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/dep", "crates/app"]
            exclude = ["bench"]
            resolver = "3"

            [workspace.package]
            version = "0.0.0"
            edition = "2024"

            [workspace.dependencies]
            dep = { path = "crates/dep", version = "=0.0.0" }
        "#},
    ),
    (
        "crates/dep/Cargo.toml",
        indoc! {r#"
            [package]
            name = "dep"
            version.workspace = true
            edition.workspace = true
        "#},
    ),
    ("crates/dep/src/lib.rs", "pub const N: u32 = 1;\n"),
    (
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            dep.workspace = true
        "#},
    ),
    ("crates/app/src/lib.rs", "pub const M: u32 = dep::N;\n"),
    (
        "Cargo.lock",
        indoc! {r#"
            # This file is automatically @generated by Cargo.
            # It is not intended for manual editing.
            version = 4

            [[package]]
            name = "app"
            version = "0.0.0"
            dependencies = [
             "dep",
            ]

            [[package]]
            name = "dep"
            version = "0.0.0"
        "#},
    ),
    (
        "bench/Cargo.toml",
        indoc! {r#"
            [package]
            name = "bench"
            version = "0.0.0"
            edition = "2024"
            publish = false

            [workspace]

            [dependencies]
            dep = { path = "../crates/dep" }
        "#},
    ),
    ("bench/src/lib.rs", "pub const B: u32 = dep::N;\n"),
    (
        "bench/Cargo.lock",
        indoc! {r#"
            # This file is automatically @generated by Cargo.
            # It is not intended for manual editing.
            version = 4

            [[package]]
            name = "bench"
            version = "0.0.0"
            dependencies = [
             "dep",
            ]

            [[package]]
            name = "dep"
            version = "0.0.0"
        "#},
    ),
    (
        ".changeset/init.md",
        indoc! {"
            ---
            app: patch
            ---

            Initial release candidate.
        "},
    ),
];

fn write_workspace_with_excluded_bench<'suite>(
    suite: &'suite Suite,
    name: &str,
) -> TestRepo<'suite> {
    let repo = TestRepo::init(suite.scenario(name));
    let _ = common::write_config(
        repo.root(),
        indoc! {r#"
            packages:
              - name: app
                path: Cargo.toml
                prerelease: rc
                publisher: none
            patterns:
              dep-requirement:
                match: 'dep = { path = "crates/dep", version = "={version}" }'
                occurrences: once
                whole_line: true
            pins:
              - file: Cargo.toml
                package: app
                patterns:
                  - dep-requirement
        "#},
    );
    for (path, body) in EXCLUDED_BENCH_FILES {
        repo.file(path, body);
    }
    let sha = repo.commit("init");
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/victor-software-house/verctl.git",
    ]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &sha]);
    repo
}

#[test]
fn bump_refreshes_excluded_bench_lockfile_and_check_versions_validates_it() {
    let suite = Suite::new("lockfile-excluded-bench");
    let repo = write_workspace_with_excluded_bench(&suite, "bench");

    let output = common::verctl()
        .current_dir(repo.path())
        .args(["bump", "--no-pr"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let root_lock = repo.root().read("Cargo.lock");
    assert_eq!(
        root_lock.matches(r#"version = "0.0.1-rc.1""#).count(),
        2,
        "{root_lock}"
    );
    let bench_lock = repo.root().read("bench/Cargo.lock");
    assert_eq!(
        bench_lock.matches(r#"version = "0.0.1-rc.1""#).count(),
        1,
        "{bench_lock}"
    );

    // check versions accepts the refreshed bench/Cargo.lock on the Version PR.
    let config = Config::load(&repo.path().join(common::TEST_CONFIG_FILE)).unwrap();
    let inputs = Inputs::new(
        repo.path().join(common::TEST_CONFIG_FILE),
        repo.path().join(".changeset"),
    );
    let check = || content::check(repo.path(), &config, &inputs, &versions::stock_candidates());
    check().unwrap();

    // Leaving bench/Cargo.lock stale fails check versions.
    let stale = bench_lock.replace(r#"version = "0.0.1-rc.1""#, r#"version = "0.0.0""#);
    repo.root().file("bench/Cargo.lock", &stale);
    let error = check().unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"
    the Version PR differs from what the version step writes at the merge-base in 1 place(s); run `ver bump --pr` to rewrite it:
    bench/Cargo.lock: records `dep` at 0.0.0, and the version step moves it to 0.0.1-rc.1
    ");

    // An unrelated move inside bench/Cargo.lock fails check versions.
    let unrelated = bench_lock.replacen(r#"version = "0.0.0""#, r#"version = "0.0.9""#, 1);
    repo.root().file("bench/Cargo.lock", &unrelated);
    let error = check().unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"
    the Version PR differs from what the version step writes at the merge-base in 1 place(s); run `ver bump --pr` to rewrite it:
    bench/Cargo.lock: `bench` moved from 0.0.0 to 0.0.9
    ");
}
