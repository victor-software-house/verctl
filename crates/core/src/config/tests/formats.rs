use indoc::indoc;
use rstest::rstest;
use verctl_test_support::{SnapshotScope, Suite};

use crate::config::{Config, DIR, STEM, discover, resolve_in};

const TOML_DOC: &str = indoc! {r#"
    owners = ["alice"]
    release_workflow = "ship.yml"
    packages = [{ name = "demo", path = "Cargo.toml" }]
    pins = [{ file = "README.md", patterns = ["readme"], package = "demo" }]
    [patterns.readme]
    match = 'version = "{version}"'
    [assets.darwin-arm64]
    [assets.linux-x64-musl]
    [packslip]
    attest = "link"
"#};

const YAML_DOC: &str = indoc! {r#"
    owners: [alice]
    release_workflow: ship.yml
    packages:
      - name: demo
        path: Cargo.toml
    patterns:
      readme:
        match: 'version = "{version}"'
    pins:
      - file: README.md
        patterns: [readme]
        package: demo
    assets:
      darwin-arm64: {}
      linux-x64-musl: {}
    packslip:
      attest: link
"#};

const COMMENTED_JSON: &str = indoc! {r#"
    {
      // JSONC allows comments and trailing commas
      "owners": ["alice"],
      "release_workflow": "ship.yml",
      "packages": [{ "name": "demo", "path": "Cargo.toml" }],
      "patterns": { "readme": { "match": "version = \"{version}\"" } },
      "pins": [{ "file": "README.md", "patterns": ["readme"], "package": "demo" }],
      "assets": { "darwin-arm64": {}, "linux-x64-musl": {} },
      "packslip": { "attest": "link" },
    }
"#};

const STRICT_JSON: &str = indoc! {r#"
    {
      "owners": ["alice"],
      "release_workflow": "ship.yml",
      "packages": [{ "name": "demo", "path": "Cargo.toml" }],
      "patterns": { "readme": { "match": "version = \"{version}\"" } },
      "pins": [{ "file": "README.md", "patterns": ["readme"], "package": "demo" }],
      "assets": { "darwin-arm64": {}, "linux-x64-musl": {} },
      "packslip": { "attest": "link" }
    }
"#};

#[rstest]
#[case::toml("toml", TOML_DOC)]
#[case::yaml("yaml", YAML_DOC)]
#[case::yml("yml", YAML_DOC)]
#[case::jsonc("jsonc", COMMENTED_JSON)]
#[case::json("json", STRICT_JSON)]
fn all_supported_config_formats_parse_identically(#[case] ext: &str, #[case] body: &str) {
    let suite = Suite::new("config-discovery");
    let baseline_dir = suite.scenario("toml-baseline");
    let baseline_file = baseline_dir.file(format!("{DIR}/{STEM}.toml"), TOML_DOC);
    let baseline = Config::load(&baseline_file).expect("load toml baseline");

    let dir = suite.scenario(ext);
    let file = dir.file(format!("{DIR}/{STEM}.{ext}"), body);
    let resolved = resolve_in(dir.path(), None).expect("resolve discovered config");
    assert_eq!(resolved, file);
    let parsed = Config::load(&resolved).expect("load config");
    let from_mem = Config::parse_as(&file, body).expect("parse_as");
    assert_eq!(format!("{parsed:#?}"), format!("{from_mem:#?}"), "{ext}");
    assert_eq!(
        format!("{parsed:#?}"),
        format!("{baseline:#?}"),
        "{ext} differed from toml"
    );
}

#[test]
fn config_discovery_rejects_duplicate_stems_and_reports_missing_toml() {
    let suite = Suite::new("config-discovery");
    let dir = suite.scenario("duplicates");
    let _guard = SnapshotScope::new()
        .path(dir.path(), "<root>")
        .bind_to_scope();
    assert_eq!(discover(dir.path()).expect("discover empty"), None);

    let missing = format!("{:#}", resolve_in(dir.path(), None).expect_err("missing"));
    insta::assert_snapshot!(missing, @"<root>/.config/ver.toml: config file not found; name the file *.json, *.jsonc, *.toml, *.yaml, or *.yml");

    dir.file(format!("{DIR}/ver.toml"), "");
    dir.file(format!("{DIR}/ver.yaml"), "");

    let dup = format!("{:#}", resolve_in(dir.path(), None).expect_err("duplicate"));
    insta::assert_snapshot!(dup, @"<root>/.config/ver: multiple config files found: <root>/.config/ver.toml, <root>/.config/ver.yaml; keep only one");
}

#[test]
fn config_load_rejects_unsupported_extension() {
    let suite = Suite::new("config-discovery");
    let dir = suite.scenario("unsupported-ext");
    let bad = dir.file("ver.txt", "packages = []");
    let error = format!("{:#}", Config::load(&bad).expect_err("unsupported ext"));
    assert!(error.contains("ver.txt"), "{error}");
}
