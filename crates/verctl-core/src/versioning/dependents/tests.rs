use std::collections::BTreeMap;
use std::path::Path;

use indoc::indoc;
use semver::Version;

use super::{Rewrite, apply_rewrites, rewrite_cargo_req, rewrite_npm_req};

fn ver(text: &str) -> Version {
    Version::parse(text).expect("semver")
}

#[test]
fn cargo_requirement_rewrites_preserve_operator_and_precision() {
    assert_eq!(rewrite_cargo_req("0.3", &ver("0.4.0")), Some("0.4".into()));
    assert_eq!(rewrite_cargo_req("0.3", &ver("0.3.3")), None);
    assert_eq!(
        rewrite_cargo_req("0.3.2", &ver("0.4.0")),
        Some("0.4.0".into())
    );
    assert_eq!(
        rewrite_cargo_req("^0.3", &ver("0.4.0")),
        Some("^0.4".into())
    );
    assert_eq!(
        rewrite_cargo_req("=0.3.2", &ver("0.3.3")),
        Some("=0.3.3".into())
    );
    assert_eq!(
        rewrite_cargo_req("~0.3.2", &ver("0.4.0")),
        Some("~0.4.0".into())
    );
    assert_eq!(rewrite_cargo_req("1", &ver("2.0.0")), Some("2".into()));
    assert_eq!(rewrite_cargo_req("1", &ver("1.9.0")), None);
    assert_eq!(
        rewrite_cargo_req("0.3", &ver("0.4.0-rc.1")),
        Some("0.4.0-rc.1".into())
    );
    assert_eq!(rewrite_cargo_req("*", &ver("2.0.0")), None);
}

#[test]
fn npm_requirement_rewrites_skip_dynamic_protocols_and_preserve_workspace_prefix() {
    assert_eq!(rewrite_npm_req("workspace:*", &ver("2.0.0")), None);
    assert_eq!(rewrite_npm_req("workspace:^", &ver("2.0.0")), None);
    assert_eq!(rewrite_npm_req("workspace:~", &ver("2.0.0")), None);
    assert_eq!(rewrite_npm_req("catalog:", &ver("2.0.0")), None);
    assert_eq!(rewrite_npm_req("catalog:default", &ver("2.0.0")), None);
    assert_eq!(
        rewrite_npm_req("workspace:^1.2.0", &ver("2.0.0")),
        Some("workspace:^2.0.0".into())
    );
    assert_eq!(rewrite_npm_req("workspace:^1.2.0", &ver("1.3.0")), None);
    assert_eq!(
        rewrite_npm_req("^1.2.0", &ver("2.0.0")),
        Some("^2.0.0".into())
    );
    assert_eq!(
        rewrite_npm_req("1.2.0", &ver("1.2.1")),
        Some("1.2.1".into())
    );
    assert_eq!(rewrite_npm_req("1.2.0", &ver("1.2.0")), None);
    assert_eq!(rewrite_npm_req("1.2", &ver("1.3.0")), Some("1.3".into()));
    assert_eq!(rewrite_npm_req("workspace:1.2", &ver("1.2.5")), None);
    assert_eq!(
        rewrite_npm_req("workspace:1.2", &ver("1.3.0")),
        Some("workspace:1.3".into())
    );
    assert_eq!(
        rewrite_npm_req(">=1.0.0 <2.0.0", &ver("2.0.0")),
        Some("^2.0.0".into())
    );
    assert_eq!(rewrite_npm_req(">=1.0.0 <2.0.0", &ver("1.5.0")), None);
    assert_eq!(rewrite_npm_req("^1.0.0 || ^2.0.0", &ver("2.1.0")), None);
    assert_eq!(
        rewrite_npm_req("^1.0.0 || ^2.0.0", &ver("3.0.0")),
        Some("^3.0.0".into())
    );
    assert_eq!(rewrite_npm_req("1.0.0 - 1.9.0", &ver("1.5.0")), None);
    assert_eq!(
        rewrite_npm_req("1.0.0 - 1.9.0", &ver("2.0.0")),
        Some("^2.0.0".into())
    );
    assert_eq!(
        rewrite_npm_req("1.2.3 || 2.0.0", &ver("1.5.0")),
        Some("^1.5.0".into())
    );
    assert_eq!(rewrite_npm_req("1.2.3 || 2.0.0", &ver("2.0.0")), None);
}

#[test]
fn cargo_toml_rewrite_keeps_comments_and_handles_inline_renamed_and_target_deps() {
    let raw = indoc! {r#"
        [package]
        name = "app"
        version = "0.1.0"

        [dependencies]
        # keep this comment
        core = { path = "../core", version = "0.3" }
        renamed = { package = "util", path = "../util", version = "=0.2.0" }
        path-only = { path = "../path-only" }
        inherited = { workspace = true }

        [target.'cfg(unix)'.dependencies]
        core = "0.3.2"
    "#};
    let bumped = BTreeMap::from([
        ("core".to_owned(), ver("0.4.0")),
        ("util".to_owned(), ver("0.2.1")),
        ("path-only".to_owned(), ver("1.0.0")),
        ("inherited".to_owned(), ver("1.0.0")),
    ]);
    let (updated, rewrites) = apply_rewrites(Path::new("app/Cargo.toml"), raw, &bumped).unwrap();
    assert_eq!(
        updated,
        indoc! {r#"
            [package]
            name = "app"
            version = "0.1.0"

            [dependencies]
            # keep this comment
            core = { path = "../core", version = "0.4" }
            renamed = { package = "util", path = "../util", version = "=0.2.1" }
            path-only = { path = "../path-only" }
            inherited = { workspace = true }

            [target.'cfg(unix)'.dependencies]
            core = "0.4.0"
        "#}
    );
    assert_eq!(
        rewrites,
        vec![
            Rewrite {
                name: "core".into(),
                new_version: "0.4.0".into(),
                from: "0.3".into(),
                to: "0.4".into(),
            },
            Rewrite {
                name: "util".into(),
                new_version: "0.2.1".into(),
                from: "=0.2.0".into(),
                to: "=0.2.1".into(),
            },
            Rewrite {
                name: "core".into(),
                new_version: "0.4.0".into(),
                from: "0.3.2".into(),
                to: "0.4.0".into(),
            },
        ]
    );
}

#[test]
fn package_json_rewrite_preserves_formatting_and_workspace_protocols() {
    let raw = indoc! {r#"
        {
          "name": "app",
          "version": "1.0.0",
          "dependencies": {
            "core": "workspace:^1.2.0",
            "util": "workspace:*",
            "stay": "^1.2.0"
          }
        }
    "#};
    let bumped = BTreeMap::from([
        ("core".to_owned(), ver("2.0.0")),
        ("util".to_owned(), ver("2.0.0")),
        ("stay".to_owned(), ver("1.3.0")),
    ]);
    let (updated, rewrites) = apply_rewrites(Path::new("app/package.json"), raw, &bumped).unwrap();
    assert_eq!(
        updated,
        indoc! {r#"
            {
              "name": "app",
              "version": "1.0.0",
              "dependencies": {
                "core": "workspace:^2.0.0",
                "util": "workspace:*",
                "stay": "^1.2.0"
              }
            }
        "#}
    );
    assert_eq!(
        rewrites,
        vec![Rewrite {
            name: "core".into(),
            new_version: "2.0.0".into(),
            from: "workspace:^1.2.0".into(),
            to: "workspace:^2.0.0".into(),
        }]
    );
}
