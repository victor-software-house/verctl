use indoc::{formatdoc, indoc};
use rstest::rstest;

use super::super::*;
use super::{PACKAGE, load};
use crate::asset_rules;

const ONE_PACKAGE: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
"};

#[test]
fn a_proposal_left_out_is_todays_title_and_message() {
    let config = load(ONE_PACKAGE).unwrap();
    assert_eq!(config.proposal.title(), "chore(release): version packages");
    assert_eq!(
        config.proposal.commit_message(),
        "chore(release): version packages"
    );
}

#[test]
fn a_title_alone_is_also_the_commit_message() {
    let config = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          title: 'chore: release'
    "})
    .unwrap();
    assert_eq!(config.proposal.title(), "chore: release");
    assert_eq!(config.proposal.commit_message(), "chore: release");
}

#[test]
fn an_empty_title_and_message_are_unset() {
    let config = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          title: ''
          commit_message: ''
    "})
    .unwrap();
    assert_eq!(config.proposal.title(), "chore(release): version packages");
    assert_eq!(
        config.proposal.commit_message(),
        "chore(release): version packages"
    );
}

#[test]
fn a_commit_message_differs_from_the_title() {
    let config = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          title: 'chore: release'
          commit_message: 'chore: release [skip ci]'
    "})
    .unwrap();
    assert_eq!(config.proposal.title(), "chore: release");
    assert_eq!(config.proposal.commit_message(), "chore: release [skip ci]");
}

#[rstest]
#[case(" release")]
#[case("")]
#[case(" ~")]
#[case(" null")]
fn a_version_label_is_refused_with_what_to_do(#[case] value: &str) {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}prepare:
          version_label:{value}
    "})
    .unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains(
            "prepare.version_label is removed: the Version PR is no longer labeled; delete this key"
        ),
        "{value:?}: {error}"
    );
}

/// A misspelled key under a package, whether its own or a flattened
/// driver field, fails the load and names the key and the package.
#[test]
fn an_unknown_key_under_a_package_fails() {
    let reports: Vec<String> = [
        "publsher: none",
        "foramt: toml",
        indoc! {"
            keys: [package.version]
                kes: [x]"},
    ]
    .into_iter()
    .map(|line| {
        let error = load(&formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                {line}
        "})
        .unwrap_err();
        format!("{error:#}")
    })
    .collect();
    insta::assert_snapshot!(reports.join("\n"), @r#"
    .config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: publsher; check the spelling
    .config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: foramt; check the spelling
    .config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: kes; check the spelling
    "#);
    load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            format: toml
            keys: [package.version]
            publisher: none
    "})
    .unwrap();
}

#[test]
fn an_unknown_key_under_a_pin_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}pins:
          - file: README.md
            package: demo
            tool: github:acme/demo
            pattern: [readme]
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("pattern"), "{error:#}");
}

#[test]
fn an_unknown_key_under_a_pattern_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}patterns:
          readme:
            match: 'demo@{{version}} in CI'
            ocurrences: many
        pins:
          - file: README.md
            package: demo
            patterns: [readme]
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("ocurrences"), "{error:#}");
}

#[test]
fn an_unknown_key_under_prepare_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}prepare:
          stages: [docs]
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("stages"), "{error:#}");
}

#[test]
fn an_unknown_key_under_proposal_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          label: release
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("label"), "{error:#}");
}

#[test]
fn publish_reads_options_or_a_whole_command() {
    let config = load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish:
              verify: false
          - name: tool
            path: tool/pyproject.toml
            publish: [uv, publish]
          - name: quiet
            path: quiet/Cargo.toml
            publish: []
    "})
    .unwrap();
    let options = config.packages[0].publish_options().unwrap();
    assert_eq!(options.get("verify"), Some(&serde_json::Value::Bool(false)));
    assert_eq!(config.packages[0].publish_command(), None);
    assert_eq!(
        config.packages[1].publish_command(),
        Some(["uv".to_owned(), "publish".to_owned()].as_slice())
    );
    assert_eq!(config.packages[2].publish_command(), Some([].as_slice()));
}

#[test]
fn publish_of_another_shape_names_all_shapes() {
    let error = load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish: 42
    "})
    .unwrap_err();
    assert!(
        format!("{error:#}").contains(
            "a mapping of publisher options, a list that is the whole upload command, or a step name from steps"
        ),
        "{error:#}"
    );
}

/// Each option belongs to the publisher the package resolves to from the
/// file alone, and the load names what to remove.
#[test]
fn options_are_checked_against_the_publisher_at_load() {
    for (yaml, message) in [
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      verify: false
            "},
            r#"package "web": bun has no publish option "verify"; its options are: access, auth, provenance"#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      provenance: maybe
            "},
            r#"package "web": publish.provenance is true, false, or "auto""#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      auth: magic
            "},
            r#"package "web": publish.auth is "auto", "token", or "oidc""#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      access: internal
            "},
            r#"package "web": publish.access is "public" or "restricted""#,
        ),
        (
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      allow_dirty: true
            "},
            r#"package "demo": cargo has no publish option "allow_dirty"; its options are: verify"#,
        ),
        (
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      verify: no thanks
            "},
            r#"package "demo": publish.verify is true or false"#,
        ),
        (
            indoc! {"
                publishers:
                  cargo:
                    argv: [cargo, publish, --workspace]
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      verify: false
            "},
            r#"package "demo": publishers.cargo replaces the upload command, which takes no options; remove publish, or the argv"#,
        ),
    ] {
        let error = load(yaml).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
}

/// Two packages, `core` and `app`, under `top` and with `app` set to
/// `app` (each a line of YAML, or empty).
fn with_owners(top: &str, app: &str) -> Result<Config> {
    load(&formatdoc! {"
        {top}
        packages:
          - name: core
            path: core/Cargo.toml
          - name: app
            path: app/Cargo.toml
            {app}
    "})
}

/// The top-level `owners` applies to every package, and a package's own
/// list replaces it for that package alone. With neither, a package has
/// no owner proof.
#[test]
fn owners_default_to_the_top_level_list() {
    let config = with_owners("owners: [any-victor]", "").unwrap();
    for name in ["core", "app"] {
        let package = config.find(name).unwrap();
        assert_eq!(
            config.owners_of(package),
            Some(["any-victor".to_owned()].as_slice()),
            "{name}"
        );
    }
    let config = with_owners("owners: [any-victor]", "owners: [any-victor, alice]").unwrap();
    assert_eq!(
        config.owners_of(config.find("app").unwrap()),
        Some(["any-victor".to_owned(), "alice".to_owned()].as_slice())
    );
    assert_eq!(
        config.owners_of(config.find("core").unwrap()),
        Some(["any-victor".to_owned()].as_slice())
    );
    let config = with_owners("", "").unwrap();
    assert_eq!(config.owners_of(config.find("app").unwrap()), None);
}

/// An empty list or a login listed twice fails the load and names the
/// field, at the top level and on a package.
#[test]
fn an_empty_or_repeated_owners_list_fails_naming_the_field() {
    for (top, app, expected) in [
        (
            "owners: []",
            "",
            "owners: must list at least one crates.io login",
        ),
        (
            "owners: [any-victor, any-victor]",
            "",
            r#"owners: lists "any-victor" twice"#,
        ),
        (
            "",
            "owners: []",
            "packages[app].owners must list at least one crates.io login",
        ),
        (
            "owners: [any-victor]",
            "owners: [alice, alice]",
            r#"packages[app].owners lists "alice" twice"#,
        ),
    ] {
        let error = format!("{:#}", with_owners(top, app).unwrap_err());
        assert!(error.contains(expected), "{top} {app}: {error}");
    }
}

/// `release_workflow` is `release.yml` when omitted, takes another file
/// name, and refuses a path or a file that is not a workflow, naming the
/// field.
#[test]
fn release_workflow_is_a_workflow_file_name() {
    assert_eq!(load(PACKAGE).unwrap().release_workflow, "release.yml");
    for name in ["self-release.yml", "publish.yaml"] {
        let config = load(&formatdoc! {"
            {PACKAGE}release_workflow: {name}
        "})
        .unwrap();
        assert_eq!(config.release_workflow, name);
    }
    for (name, problem) in [
        (
            ".github/workflows/release.yml",
            "be a file name under .github/workflows/",
        ),
        (
            "release.toml",
            "name a workflow file, ending in .yml or .yaml",
        ),
        (r#""""#, "be a file name under .github/workflows/"),
    ] {
        let error = load(&formatdoc! {"
            {PACKAGE}release_workflow: {name}
        "})
        .unwrap_err();
        let error = format!("{error:#}");
        assert!(
            error.contains(&format!("release_workflow: must {problem}")),
            "{name}: {error}"
        );
    }
}

/// `release_checks` is `[registry, trust]` when omitted, takes `[]` and
/// any one name, and refuses a name listed twice or one release does not
/// run, naming the field.
#[test]
fn release_checks_name_the_checks_release_runs() {
    assert_eq!(
        load(PACKAGE).unwrap().release_checks,
        [ReleaseCheck::Registry, ReleaseCheck::Trust]
    );
    for (list, expected) in [
        ("[]", [].as_slice()),
        ("[registry]", [ReleaseCheck::Registry].as_slice()),
        (
            "[trust, registry]",
            [ReleaseCheck::Trust, ReleaseCheck::Registry].as_slice(),
        ),
    ] {
        let config = load(&formatdoc! {"
            {PACKAGE}release_checks: {list}
        "})
        .unwrap();
        assert_eq!(config.release_checks, expected, "{list}");
    }
    let error = format!(
        "{:#}",
        load(&formatdoc! {"
            {PACKAGE}release_checks: [registry, registry]
        "})
        .unwrap_err()
    );
    assert!(
        error.contains(r#"release_checks: lists "registry" twice"#),
        "{error}"
    );
    let error = format!(
        "{:#}",
        load(&formatdoc! {"
            {PACKAGE}release_checks: [versions]
        "})
        .unwrap_err()
    );
    for name in ["release_checks", "versions", "registry", "trust"] {
        assert!(error.contains(name), "{name}: {error}");
    }
}

#[test]
fn asset_formats_and_names_load_and_validate() {
    let config = load(&formatdoc! {"
        {PACKAGE}assets:
          linux-x64: {{}}
          darwin-arm64:
            format: zip
          macos-pkg:
            format: raw
            file: build/App.pkg
          external-pkg:
            format: raw
            external: true
            name: Other.pkg
    "})
    .unwrap();
    let targets = &config.assets.as_ref().unwrap().targets;
    assert_eq!(targets["linux-x64"].format, AssetFormat::TarGz);
    assert_eq!(targets["darwin-arm64"].format, AssetFormat::Zip);
    assert_eq!(targets["macos-pkg"].format, AssetFormat::Raw);
    assert!(!targets["macos-pkg"].external);
    assert!(targets["external-pkg"].external);
    assert_eq!(
        asset_rules::asset_name(
            "darwin-arm64",
            &targets["darwin-arm64"],
            "demo",
            "1.2.3",
            Some("darwin"),
            Some("arm64"),
            Some("aarch64-apple-darwin"),
        ),
        Some("demo_1.2.3_macos_arm64.zip".to_owned())
    );
    assert_eq!(
        asset_rules::asset_name(
            "macos-pkg",
            &targets["macos-pkg"],
            "demo",
            "1.2.3",
            None,
            None,
            None,
        ),
        Some("App.pkg".to_owned())
    );
    assert_eq!(
        asset_rules::asset_name(
            "external-pkg",
            &targets["external-pkg"],
            "demo",
            "1.2.3",
            None,
            None,
            None,
        ),
        Some("Other.pkg".to_owned())
    );
}

#[test]
fn invalid_asset_format_and_name_combinations_fail_load() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    format: 7z
            "},
            "tar.gz, zip, or raw",
        ),
        (
            indoc! {"
                assets:
                  linux-x64:
                    name: demo.tar.gz
                    tarball: demo.tar.gz
            "},
            "assets.linux-x64.tarball",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    tarball: App.tar.gz
                    file: build/App.pkg
            "},
            "assets.macos-pkg.tarball",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
            "},
            "assets.macos-pkg.file",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    external: true
            "},
            "assets.macos-pkg.name",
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
fn invalid_raw_file_and_generated_combinations_fail_load() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    format: tar.gz
                    file: build/demo
            "},
            "assets.linux-x64.file",
        ),
        (
            indoc! {"
                assets:
                  dir: dist
                  files: [demo]
                  macos-pkg:
                    format: raw
                    file: build/App.pkg
                    files: [App.pkg]
            "},
            "assets.macos-pkg.files",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    file: ../App.pkg
            "},
            "must stay inside the repository",
        ),
        (
            indoc! {r#"
                assets:
                  generated:
                    - path: share/usage/{bin}.kdl
                      run: ["{binary}", --usage-spec]
                  macos-pkg:
                    format: raw
                    file: build/App.pkg
            "#},
            "assets.generated",
        ),
        (
            indoc! {"
                assets:
                  first-pkg:
                    format: raw
                    file: build/App.pkg
                  second-pkg:
                    format: raw
                    external: true
                    name: App.pkg
            "},
            "App.pkg",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}
