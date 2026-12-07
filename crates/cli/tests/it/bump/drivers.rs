use indoc::indoc;
use verctl::config::Config;
use verctl::driver::{CommandSpec, Driver, Format};
use verctl::fragment::parse_str;
use verctl::prepare;

use crate::common;
use crate::common::Suite;

#[test]
fn detects_bun_from_lockfile() {
    let suite = Suite::new("bump-detects-bun");
    let root = suite.scenario("bun");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: package.json
        "},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    );
    root.file("bun.lock", "{}\n");
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), Some("bun install"));
}

#[test]
fn a_cargo_lock_asks_for_the_narrowest_refresh() {
    let suite = Suite::new("bump-cargo-lock");
    let root = suite.scenario("cargo");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "1.0.0"
        "#},
    );
    root.file("Cargo.lock", "version = 4\n");
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    // `generate-lockfile` would re-resolve the whole graph and move
    // dependencies the bump never touched.
    assert_eq!(plan[0].driver.after(), Some("cargo update --workspace"));
}

#[test]
fn no_cargo_lock_asks_for_nothing() {
    let suite = Suite::new("bump-no-cargo-lock");
    let root = suite.scenario("cargo");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: Cargo.toml
        "},
    );
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "app"
            version = "1.0.0"
        "#},
    );
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), None);
}

#[test]
fn detects_pnpm_from_lockfile() {
    let suite = Suite::new("bump-detects-pnpm");
    let root = suite.scenario("pnpm");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: package.json
        "},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    );
    root.file("pnpm-lock.yaml", "lockfileVersion: '9'\n");
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), Some("pnpm install"));
}

#[test]
fn package_after_overrides_detection() {
    let suite = Suite::new("bump-after-override");
    let root = suite.scenario("override");
    let config_path = common::write_config(
        &root,
        indoc! {"
            packages:
              - name: app
                path: package.json
                after: mise run install
        "},
    );
    root.file(
        "package.json",
        indoc! {r#"
            { "name": "app", "version": "1.0.0" }
        "#},
    );
    root.file("bun.lock", "{}\n");
    let config = Config::load(&config_path).expect("load");
    let fragment = parse_str(
        indoc! {"
            ---
            app: patch
            ---

            Patch.
        "},
        "a.md",
    )
    .expect("frag");
    let plan = prepare::plan(&config, &[fragment], root.path()).expect("plan");
    assert_eq!(plan[0].driver.after(), Some("mise run install"));
}

#[test]
fn json_write_follows_the_full_key_path() {
    let raw = indoc! {r#"
        {
          "version": "2.0.0",
          "workspaces": {
            "app": {
              "version": "2.0.0"
            }
          }
        }
    "#};
    let driver = Driver::Path {
        format: Format::Json,
        keys: vec!["workspaces.app.version".into()],
        after: None,
    };
    let next = driver.write(raw, "2.1.0").expect("write");
    assert!(next.contains(r#""version": "2.1.0""#), "{next}");
    assert_eq!(next.matches(r#""2.0.0""#).count(), 1, "{next}");
    assert_eq!(next.matches(r#""2.1.0""#).count(), 1, "{next}");
    assert_eq!(driver.read(&next).expect("read"), "2.1.0");
}

#[test]
fn argv_driver_reads_and_writes_without_a_shell() {
    let driver = Driver::Command {
        read: CommandSpec::Argv(vec!["tr".into(), "-d".into(), "\n".into()]),
        write: CommandSpec::Argv(vec!["printenv".into(), "VERCTL_VERSION".into()]),
        after: None,
    };
    assert_eq!(driver.read("1.2.3\n").expect("read"), "1.2.3");
    assert_eq!(
        driver.write("1.2.3\n", "1.2.4").expect("write").trim(),
        "1.2.4"
    );
}

#[test]
fn argv_write_driver_does_not_deadlock_on_large_stdin() {
    let driver = Driver::Command {
        read: CommandSpec::Argv(vec!["tr".into(), "-d".into(), "\n".into()]),
        write: CommandSpec::Argv(vec!["cat".into()]),
        after: None,
    };
    let payload = format!("{}\n", "x".repeat(200_000));
    let out = driver.write(&payload, "9.9.9").expect("write");
    assert_eq!(out, payload);
}
