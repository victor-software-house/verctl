use indoc::{formatdoc, indoc};
use verctl_test_support::{SnapshotScope, Suite};

use super::super::*;
use super::{PACKAGE, load};

#[test]
fn trusted_publishing_only_defaults_true_and_supports_overrides() {
    let default_cfg = load(PACKAGE).unwrap();
    assert!(default_cfg.trusted_publishing_only);
    assert!(default_cfg.trusted_publishing_only_of(&default_cfg.packages[0]));

    let overridden = load(indoc! {"
        trusted_publishing_only: false
        packages:
          - name: inherited
            path: a/Cargo.toml
          - name: strict
            path: b/Cargo.toml
            trusted_publishing_only: true
    "})
    .unwrap();
    assert!(!overridden.trusted_publishing_only);
    assert!(!overridden.trusted_publishing_only_of(&overridden.packages[0]));
    assert!(overridden.trusted_publishing_only_of(&overridden.packages[1]));
}

#[test]
fn steps_and_attach_points_parse_and_resolve() {
    let cfg = load(indoc! {"
        steps:
          version-file:
            task: version:write-file
            writes: [src/version.rs]
          smoke:
            run: [bun, run, smoke]
          announce:
            task: release:announce
            check: [bun, run, announce:sent]
        at:
          version: [version-file]
          verify: [smoke]
          released: [announce]
        packages:
          - name: demo
            path: Cargo.toml
    "})
    .unwrap();
    assert_eq!(
        cfg.steps["version-file"].argv(),
        vec!["mise", "run", "--raw", "version:write-file"]
    );
    assert_eq!(cfg.steps["smoke"].argv(), vec!["bun", "run", "smoke"]);
    assert_eq!(cfg.at.released, vec!["announce"]);
}

#[test]
fn ecosystems_and_publish_step_override_parse() {
    let cfg = load(indoc! {"
        steps:
          demo-publish: { task: release:demo }
          uv-lock: { run: [uv, lock], writes: [uv.lock] }
          pypi-publish: { run: [uv, publish] }
        ecosystems:
          uv-python:
            lockfile: uv-lock
            publish: pypi-publish
        packages:
          - name: demo
            path: Cargo.toml
            publish: demo-publish
          - name: pytool
            path: pyproject.toml
            ecosystem: uv-python
    "})
    .unwrap();
    assert_eq!(cfg.packages[0].publish_step(), Some("demo-publish"));
    assert_eq!(cfg.packages[1].lockfile_step(&cfg), Some("uv-lock"));
    assert_eq!(
        cfg.packages[1].effective_publish_step(&cfg),
        Some("pypi-publish")
    );
}

#[test]
fn explicit_publisher_overrides_ecosystem_publish_step() {
    let cfg = load(indoc! {"
        steps:
          eco-publish: { run: [echo, eco] }
        ecosystems:
          custom:
            publish: eco-publish
        packages:
          - name: demo
            path: Cargo.toml
            ecosystem: custom
            publisher: cargo
    "})
    .unwrap();
    assert_eq!(cfg.packages[0].effective_publish_step(&cfg), None);
}

#[test]
fn release_only_ecosystem_rejects_publish_options() {
    let error = format!(
        "{:#}",
        load(indoc! {"
            steps:
              uv-lock: { run: [uv, lock], writes: [uv.lock] }
            ecosystems:
              lock-only:
                lockfile: uv-lock
            packages:
              - name: demo
                path: VERSION
                ecosystem: lock-only
                publish:
                  verify: false
        "})
        .expect_err("release-only ecosystem must reject publish options")
    );
    assert!(error.contains("publish"), "{error}");
}

#[test]
fn invalid_steps_at_and_ecosystems_are_refused() {
    for (snippet, expected) in [
        (
            indoc! {"
                steps:
                  both:
                    task: a
                    run: [b]
                at:
                  verify: [both]
            "},
            "set either task or run, not both",
        ),
        (
            indoc! {"
                steps:
                  neither: {}
                at:
                  verify: [neither]
            "},
            "must set either task or run",
        ),
        (
            indoc! {"
                steps:
                  unused:
                    run: [true]
            "},
            "nothing references it",
        ),
        (
            indoc! {"
                steps:
                  announce:
                    run: [echo, hi]
                at:
                  released: [announce]
            "},
            "declares no check",
        ),
        (
            indoc! {"
                steps:
                  dirty:
                    run: [true]
                    writes: [out.txt]
                at:
                  verify: [dirty]
            "},
            "verify steps may change nothing",
        ),
        (
            indoc! {"
                at:
                  version: [missing]
            "},
            "not declared under steps",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                at:
                  verify: [ok, ok]
            "},
            "twice",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                ecosystems:
                  cargo:
                    publish: ok
            "},
            "built-in ecosystem",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                ecosystems:
                  unused-eco:
                    publish: ok
            "},
            "no package selects it",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn macos_signing_fields_parse_cleanly() {
    let config = load(&formatdoc! {r#"
        {PACKAGE}
        runners:
          mac:
            labels: [xcode-27]
        assets:
          darwin-arm64:
            macos_signing: app
            info_plist: packaging/Info.plist
            sign: [mise, run, macos:sign-binary, "{{binary}}"]
          macos-pkg:
            runner: mac
            os: darwin
            arch: arm64
            format: raw
            file: build/App.pkg
            macos_signing: installer
    "#})
    .unwrap();
    let assets = config.assets.as_ref().unwrap();
    let cli = &assets.targets["darwin-arm64"];
    assert_eq!(cli.macos_signing, MacosSigning::App);
    assert_eq!(
        cli.info_plist.as_deref(),
        Some(Path::new("packaging/Info.plist"))
    );
    assert_eq!(
        cli.sign.as_deref(),
        Some(
            &[
                "mise".to_owned(),
                "run".to_owned(),
                "macos:sign-binary".to_owned(),
                "{binary}".to_owned(),
            ][..]
        )
    );
    let pkg = &assets.targets["macos-pkg"];
    assert_eq!(pkg.macos_signing, MacosSigning::Installer);
}

#[test]
fn macos_signing_rejects_invalid_combinations() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    macos_signing: app
            "},
            "assets.linux-x64.macos_signing",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    info_plist: packaging/Info.plist
            "},
            "assets.darwin-arm64.info_plist",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-pkg:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    file: build/App.pkg
                    macos_signing: installer
                    info_plist: packaging/Info.plist
            "},
            "assets.macos-pkg.info_plist",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    sign: [codesign]
            "},
            "assets.darwin-arm64.sign",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    macos_signing: app
                    sign: []
            "},
            "assets.darwin-arm64.sign",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bin:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    file: build/tool.dmg
                    macos_signing: app
            "},
            "assets.macos-bin.file",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn multi_file_raw_outputs_and_attest_parse_cleanly() {
    let config = load(&formatdoc! {"
        {PACKAGE}
        runners:
          mac:
            labels: [xcode-27]
        assets:
          attest: true
          macos-bundle:
            runner: mac
            os: darwin
            arch: arm64
            format: raw
            macos_signing: installer
            outputs:
              - file: build/app.pkg
              - file: build/App.app.zip
                name: App-{{version}}.app.zip
              - file: build/app.mobileconfig
    "})
    .unwrap();
    let assets = config.assets.as_ref().unwrap();
    assert_eq!(assets.attest, Some(Attest::True));
    assert!(Assets::is_setting("attest"));
    assert_eq!(
        assets.targets["macos-bundle"]
            .outputs
            .as_ref()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn multi_file_raw_outputs_and_attest_reject_invalid_configs() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.linux-x64.outputs only applies when format is raw",
        ),
        (
            indoc! {"
                assets:
                  macos-bundle:
                    format: raw
                    external: true
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set when external is true",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    outputs: []
            "},
            "assets.macos-bundle.outputs must declare at least one output",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    file: build/app.pkg
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set beside file",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    name: App.pkg
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set beside name",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn multi_file_raw_outputs_reject_clashes_and_invalid_signing() {
    for (snippet, expected) in [
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    outputs:
                      - file: build/a/app.pkg
                      - file: build/b/app.pkg
            "},
            "writes app.pkg more than once",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    macos_signing: installer
                    outputs:
                      - file: build/app.pkg
                      - file: build/tool.dmg
            "},
            "assets.macos-bundle.outputs[1].file",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn standalone_assets_attest_rejects_invalid_configs() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  attest: link
                  linux-x64: {}
                packslip:
                  attest: true
            "},
            "conflicts with packslip.attest",
        ),
        (
            indoc! {"
                assets:
                  attest: true
            "},
            "needs at least one assets target",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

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

#[test]
fn npm_publish_options_cover_restricted_token_and_provenance_modes() {
    use crate::publisher_spec::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmPublish};

    assert_eq!(NpmPacker::from_name("cargo"), None);
    assert_eq!(NpmAccess::Restricted.as_str(), "restricted");

    let cfg = Config::parse(indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              access: restricted
              auth: token
              provenance: false
    "})
    .expect("valid restricted token config");
    let opts = NpmPublish::read("web", "bun", cfg.packages[0].publish_options()).expect("read");
    assert_eq!(opts.access, Some(NpmAccess::Restricted));
    assert_eq!(opts.auth, NpmAuth::Token);
    assert_eq!(opts.provenance, NpmProvenance::Never);
    assert_eq!(
        opts.note().as_deref(),
        Some("access restricted, auth token, no provenance")
    );

    let auto_cfg = Config::parse(indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              auth: auto
              provenance: auto
    "})
    .expect("valid auto config");
    let auto_opts =
        NpmPublish::read("web", "bun", auto_cfg.packages[0].publish_options()).expect("auto");
    assert_eq!(auto_opts.note(), None);
}
