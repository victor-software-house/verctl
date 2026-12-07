mod assets;
mod formats;
mod patterns;
mod proposal;
mod publish;
mod signing;
mod steps;
mod vendored;

use std::path::Path;

use anyhow::Result;
use indoc::{formatdoc, indoc};

use super::{Attest, Config, Prerelease, root_of};

/// A whole config, so what is under test is what a repo actually writes.
fn load(body: &str) -> Result<Config> {
    Config::parse(body)
}

/// The one package every fixture below needs, and nothing else.
const PACKAGE: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
"};

/// `publisher: none` uploads nothing, so a registry or an upload command
/// beside it fails the load instead of being ignored.
#[test]
fn a_release_only_package_names_no_registry() {
    let config = load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
    "})
    .unwrap();
    assert_eq!(config.packages[0].publisher.as_deref(), Some("none"));
    let error = load(&formatdoc! {r#"
        {PACKAGE}
        publishers:
          none:
            argv: ["true"]
    "#})
    .expect_err("publishers.none is reserved");
    assert!(
        format!("{error:#}").contains("publishers.none is reserved"),
        "{error:#}"
    );
    for extra in ["registry: crates-io", "publish: [cargo, publish]"] {
        let error = load(&formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
                {extra}
        "})
        .expect_err(extra);
        assert!(
            format!("{error:#}").contains("has publisher: none"),
            "{extra}: {error:#}"
        );
    }
}

/// `packslip` is a mapping of `manifest`, `attest` and `pubkey`, and the
/// path form it replaced fails with the mapping to write.
#[test]
fn packslip_is_a_mapping_and_the_path_form_shows_it() {
    let with = |packslip: &str| {
        load(&formatdoc! {"
            {PACKAGE}
            assets:
              linux-x64: {{}}
            packslip: {packslip}
        "})
    };
    let both = with("{ manifest: .config/packslip.toml, attest: link }").unwrap();
    let both = both.packslip.expect("packslip");
    assert_eq!(
        both.manifest.as_deref(),
        Some(Path::new(".config/packslip.toml"))
    );
    assert_eq!(both.attest, Attest::Link);
    let off = with("{ attest: false }")
        .unwrap()
        .packslip
        .expect("packslip");
    assert_eq!((off.manifest, off.attest), (None, Attest::False));
    let empty = with("{}").unwrap().packslip.expect("packslip");
    assert_eq!(
        (empty.manifest, empty.attest, empty.pubkey),
        (None, Attest::True, None)
    );
    let keyed = with("{ pubkey: RWQexample }")
        .unwrap()
        .packslip
        .expect("packslip");
    assert_eq!(keyed.pubkey.as_deref(), Some("RWQexample"));
    let report = format!(
        "{:#}",
        with(".config/packslip.toml").expect_err("path form")
    );
    assert!(
        report.contains("packslip: { manifest: .config/packslip.toml }"),
        "{report}"
    );
}

/// A `pubkey` with no text in it fails the load, naming the field.
#[test]
fn a_blank_pubkey_fails_the_load() {
    let reports: Vec<String> = ["''", "'  '"]
        .into_iter()
        .map(|blank| {
            let error = load(&formatdoc! {"
                {PACKAGE}
                assets:
                  linux-x64: {{}}
                packslip: {{ pubkey: {blank} }}
            "})
            .expect_err(blank);
            format!("{blank}: {error:#}")
        })
        .collect();
    insta::assert_snapshot!(reports.join("\n"), @"
    '': .config/ver.yaml:7:21: packslip.pubkey: cannot be empty — it is the line of the release.pub that `packslip keygen` wrote
    '  ': .config/ver.yaml:7:21: packslip.pubkey: cannot be empty — it is the line of the release.pub that `packslip keygen` wrote
    ");
}

/// An `attest` that is not `true`, `link`, or `false` names the field and
/// the three values.
#[test]
fn an_unknown_attest_mode_names_the_three_values() {
    let reports: Vec<String> = [
        indoc! {"
            assets:
              linux-x64: {}
            packslip: { attest: maybe }
        "},
        indoc! {"
            assets:
              attest: maybe
              linux-x64: {}
        "},
    ]
    .into_iter()
    .map(|snippet| {
        let error = load(&format!("{PACKAGE}{snippet}")).expect_err("maybe is no mode");
        format!("{error:#}")
    })
    .collect();
    insta::assert_snapshot!(reports.join("\n"), @r#"
    .config/ver.yaml:6:21: attest must be true, link, or false, not "maybe"
    .config/ver.yaml:5:11: attest must be true, link, or false, not "maybe"
    "#);
}

/// A target's `packslip` table is kept as written, and renders as TOML.
#[test]
fn a_target_packslip_table_is_kept_unread() {
    let config = load(&formatdoc! {r#"
        {PACKAGE}
        assets:
          darwin-arm64:
            packslip:
              requires: {{ os_min: "11.0" }}
    "#})
    .unwrap();
    let table = config.assets.expect("assets").targets["darwin-arm64"]
        .packslip
        .clone();
    assert_eq!(table.to_string(), "requires = { os_min = \"11.0\" }\n");
}

/// A target that sets no `packslip` has an empty table.
#[test]
fn a_target_without_a_packslip_table_has_an_empty_one() {
    let config = load(&formatdoc! {"
        {PACKAGE}
        assets:
          linux-x64: {{}}
    "})
    .unwrap();
    let table = &config.assets.expect("assets").targets["linux-x64"].packslip;
    assert_eq!(table.entries().count(), 0);
}

/// The tarball's `path` is verctl's to write, and TOML has no null.
#[test]
fn a_target_packslip_table_refuses_a_path_and_a_null() {
    for (key, said) in [
        ("path: elsewhere.tar.gz", "packslip.path"),
        ("requires: ~", "null has no TOML form"),
    ] {
        let error = load(&formatdoc! {"
            {PACKAGE}
            assets:
              darwin-arm64:
                packslip:
                  {key}
        "})
        .expect_err(key);
        let report = format!("{error:#}");
        assert!(report.contains(said), "{key}: {report}");
    }
}

/// A candidate tag is lowercase letters. Another spelling fails the load,
/// naming the package and the field.
#[test]
fn a_prerelease_is_lowercase_letters() {
    for tag in ["rc", "alpha", "beta", "next", "canary"] {
        let config = load(&formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                prerelease: {tag}
        "})
        .expect(tag);
        let spec = config.find("demo").expect("demo");
        assert_eq!(spec.prerelease.as_ref().map(Prerelease::as_str), Some(tag));
    }
    let rejected: Vec<String> = ["rc1", "RC", "rc.1", "1", "x", "latest", r#""""#]
        .into_iter()
        .map(|tag| {
            let error = load(&formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    prerelease: {tag}
            "})
            .expect_err(tag);
            format!("{tag}: {error:#}")
        })
        .collect();
    insta::assert_snapshot!(rejected.join("\n"), @r#"
    rc1: .config/ver.yaml:2:3: packages: package "demo" has prerelease "rc1", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    RC: .config/ver.yaml:2:3: packages: package "demo" has prerelease "RC", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    rc.1: .config/ver.yaml:2:3: packages: package "demo" has prerelease "rc.1", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    1: .config/ver.yaml:2:3: packages: package "demo" has prerelease "1", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    x: .config/ver.yaml:2:3: packages: package "demo" has prerelease "x", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    latest: .config/ver.yaml:2:3: packages: package "demo" has prerelease "latest", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    "": .config/ver.yaml:2:3: packages: package "demo" has prerelease "", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    "#);
}

/// `marker: true` already marks where the version is. A driver beside it
/// fails the load instead of being ignored. `after` still applies.
#[test]
fn a_marker_names_no_driver() {
    for extra in [
        "driver: cargo",
        "format: toml",
        "keys: [project.version]",
        "read: [cat]",
        "write: [cat]",
    ] {
        let error = load(&formatdoc! {"
            packages:
              - name: ci
                path: ci.yml
                marker: true
                {extra}
        "})
        .expect_err(extra);
        assert!(
            format!("{error:#}").contains("has marker: true"),
            "{extra}: {error:#}"
        );
    }
    load(indoc! {"
        packages:
          - name: ci
            path: ci.yml
            marker: true
            after: mise run render
    "})
    .expect("after runs beside a marker");
}

/// No stock recipe uploads to the Python Package Index, so a Python
/// package names its publisher, or `none`, before anything is released.
#[test]
fn a_python_package_names_its_publisher() {
    let error = load(indoc! {"
        packages:
          - name: demo
            path: pyproject.toml
    "})
    .expect_err("no publisher");
    assert!(
        format!("{error:#}").contains("needs a publisher"),
        "{error:#}"
    );
    for named in [
        "publisher: none",
        "publish: [uv, publish]",
        "publisher: pypi",
    ] {
        load(&formatdoc! {"
            packages:
              - name: demo
                path: pyproject.toml
                {named}
            publishers:
              pypi:
                argv: [uv, publish]
        "})
        .unwrap_or_else(|error| panic!("{named}: {error:#}"));
    }
    load(indoc! {"
        packages:
          - name: demo
            path: pyproject.toml
        publishers:
          demo:
            argv: [uv, publish]
    "})
    .expect("a publishers entry under the package name");
}

/// A `path` is relative to the repository, not to the directory the
/// declarations happen to sit in, so `.config` never lands in front of it.
#[test]
fn the_root_is_the_directory_holding_the_config_dir() {
    let cases = [
        (".config/ver.toml", "."),
        (".config/ver.yaml", "."),
        ("crates/foo/.config/ver.toml", "crates/foo"),
        ("/srv/repo/.config/ver.toml", "/srv/repo"),
        ("ver.toml", "."),
        ("/tmp/scratch/ver.yaml", "/tmp/scratch"),
    ];
    for (config, expected) in cases {
        assert_eq!(root_of(Path::new(config)), Path::new(expected), "{config}");
    }
}
