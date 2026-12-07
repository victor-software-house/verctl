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
use rstest::rstest;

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
}

#[rstest]
#[case::registry("registry: crates-io")]
#[case::publish("publish: [cargo, publish]")]
fn a_release_only_package_refuses_registry_or_publish(#[case] extra: &str) {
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
#[rstest]
#[case::empty("''")]
#[case::whitespace("'  '")]
fn a_blank_pubkey_fails_the_load(#[case] blank: &str) {
    let error = load(&formatdoc! {"
        {PACKAGE}
        assets:
          linux-x64: {{}}
        packslip: {{ pubkey: {blank} }}
    "})
    .expect_err(blank);
    assert_eq!(
        format!("{error:#}"),
        ".config/ver.yaml:7:21: packslip.pubkey: cannot be empty — it is the line of the release.pub that `packslip keygen` wrote"
    );
}

/// An `attest` that is not `true`, `link`, or `false` names the field and
/// the three values.
#[rstest]
#[case::packslip_attest(
    indoc! {"
        assets:
          linux-x64: {}
        packslip: { attest: maybe }
    "},
    r#".config/ver.yaml:6:21: attest must be true, link, or false, not "maybe""#,
)]
#[case::assets_attest(
    indoc! {"
        assets:
          attest: maybe
          linux-x64: {}
    "},
    r#".config/ver.yaml:5:11: attest must be true, link, or false, not "maybe""#,
)]
fn an_unknown_attest_mode_names_the_three_modes(#[case] snippet: &str, #[case] expected: &str) {
    let error = load(&format!("{PACKAGE}{snippet}")).expect_err("maybe is no mode");
    assert_eq!(format!("{error:#}"), expected);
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
#[rstest]
#[case::path("path: elsewhere.tar.gz", "packslip.path")]
#[case::null("requires: ~", "null has no TOML form")]
fn a_target_packslip_table_refuses_a_path_and_a_null(#[case] key: &str, #[case] said: &str) {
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

/// A candidate tag is lowercase letters.
#[rstest]
#[case::rc("rc")]
#[case::alpha("alpha")]
#[case::beta("beta")]
#[case::next("next")]
#[case::canary("canary")]
fn a_prerelease_is_lowercase_letters(#[case] tag: &str) {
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

/// Another prerelease spelling fails the load, naming the package and the
/// field.
#[rstest]
#[case::digits("rc1", "rc1")]
#[case::uppercase("RC", "RC")]
#[case::dot("rc.1", "rc.1")]
#[case::number("1", "1")]
#[case::x_range("x", "x")]
#[case::latest("latest", "latest")]
#[case::empty(r#""""#, "")]
fn an_invalid_prerelease_fails_the_load(#[case] raw: &str, #[case] rendered: &str) {
    let error = load(&formatdoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            prerelease: {raw}
    "})
    .expect_err(raw);
    let expected = format!(
        r#".config/ver.yaml:2:3: packages: package "demo" has prerelease "{rendered}", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals"#
    );
    assert_eq!(format!("{error:#}"), expected);
}

/// `marker: true` already marks where the version is. A driver beside it
/// fails the load instead of being ignored.
#[rstest]
#[case::driver("driver: cargo")]
#[case::format("format: toml")]
#[case::keys("keys: [project.version]")]
#[case::read("read: [cat]")]
#[case::write("write: [cat]")]
fn a_marker_names_no_driver(#[case] extra: &str) {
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

/// `after` still applies alongside `marker: true`.
#[test]
fn a_marker_allows_after() {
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

#[rstest]
#[case::publisher_none("publisher: none")]
#[case::inline_publish("publish: [uv, publish]")]
#[case::named_publisher("publisher: pypi")]
fn a_python_package_accepts_a_declared_publisher(#[case] named: &str) {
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

/// A `path` is relative to the repository, not to the directory the
/// declarations happen to sit in, so `.config` never lands in front of it.
#[rstest]
#[case::root_toml(".config/ver.toml", ".")]
#[case::root_yaml(".config/ver.yaml", ".")]
#[case::nested_crate("crates/foo/.config/ver.toml", "crates/foo")]
#[case::absolute_config("/srv/repo/.config/ver.toml", "/srv/repo")]
#[case::bare_filename("ver.toml", ".")]
#[case::absolute_plain("/tmp/scratch/ver.yaml", "/tmp/scratch")]
fn the_root_is_the_directory_holding_the_config_dir(#[case] config: &str, #[case] expected: &str) {
    assert_eq!(root_of(Path::new(config)), Path::new(expected), "{config}");
}
