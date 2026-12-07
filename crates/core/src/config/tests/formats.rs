use indoc::indoc;
use verctl_test_support::{SnapshotScope, Suite};

use super::super::{Config, DIR, STEM, discover, resolve_in};

#[test]
fn all_supported_config_formats_parse_identically() {
    let toml_doc = indoc! {r#"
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
    let yaml_doc = indoc! {r#"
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
    let commented_json = indoc! {r#"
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
    let strict_json = indoc! {r#"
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

    let suite = Suite::new("config-discovery");
    let mut rendered: Vec<(&str, String)> = Vec::new();
    for (ext, body) in [
        ("toml", toml_doc),
        ("yaml", yaml_doc),
        ("yml", yaml_doc),
        ("jsonc", commented_json),
        ("json", strict_json),
    ] {
        let dir = suite.scenario(ext);
        let file = dir.file(format!("{DIR}/{STEM}.{ext}"), body);
        let resolved = resolve_in(dir.path(), None).expect("resolve discovered config");
        assert_eq!(resolved, file);
        let parsed = Config::load(&resolved).expect("load config");
        let from_mem = Config::parse_as(&file, body).expect("parse_as");
        assert_eq!(format!("{parsed:#?}"), format!("{from_mem:#?}"), "{ext}");
        rendered.push((ext, format!("{parsed:#?}")));
    }

    let (_, baseline) = &rendered[0];
    for (ext, snapshot) in &rendered[1..] {
        assert_eq!(snapshot, baseline, "{ext} differed from toml");
    }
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
