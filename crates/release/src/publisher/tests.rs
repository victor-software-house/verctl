mod resolution;

use std::collections::BTreeMap;
use std::path::Path;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl_core::config::Config;
use verctl_registry::Check;
use verctl_test_support::{Root, Suite};

use super::{PublisherSpec, expand, registry_check, resolve, resolve_for_version};

fn words(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

#[test]
fn a_misspelt_placeholder_fails_instead_of_dropping_its_argument() {
    let ctx = BTreeMap::from([("dir", "pkg".to_owned())]);
    let error = expand(&words(&["publish", "--registry", "{registr}"]), &ctx)
        .unwrap_err()
        .to_string();
    insta::assert_snapshot!(error, @r#"argument "{registr}" uses {registr}, which has no value for this package; the placeholders with a value are {dir}"#);
}

#[test]
fn a_known_placeholder_without_a_value_fails() {
    let ctx = BTreeMap::from([("dir", "pkg".to_owned())]);
    let error = expand(&words(&["publish", "--registry", "{registry}"]), &ctx)
        .unwrap_err()
        .to_string();
    assert!(error.contains("{registry}"), "{error}");
}

#[test]
fn braces_that_are_not_a_placeholder_pass_through() {
    let ctx = BTreeMap::from([("dir", "pkg".to_owned())]);
    let argv = expand(&words(&["--meta", r#"{"a": 1}"#, "{dir}"]), &ctx).unwrap();
    assert_eq!(argv, words(&["--meta", r#"{"a": 1}"#, "pkg"]));
}

#[test]
fn stock_cargo_and_bun_are_recipes() {
    let cargo = PublisherSpec::stock("cargo").unwrap();
    let (_, argv) = cargo
        .render("cargo", Path::new("Cargo.toml"), None)
        .unwrap();
    assert_eq!(
        argv,
        [
            "cargo",
            "publish",
            "--locked",
            "--manifest-path",
            "Cargo.toml"
        ]
    );
    let bun = PublisherSpec::stock("bun").unwrap();
    let (_, argv) = bun
        .render("bun", Path::new("packages/pkg/package.json"), None)
        .unwrap();
    assert_eq!(
        argv,
        [
            "bun",
            "publish",
            "--tolerate-republish",
            "--cwd",
            "packages/pkg",
            "--access",
            "public",
        ]
    );
}

/// Resolves the upload of the first package of `yaml` at `version`, in
/// the tree `manifests` builds, with the root a placeholder renders into.
fn upload_at(yaml: &str, version: &str) -> (Vec<String>, String) {
    let suite = Suite::new("publisher-upload");
    let root = manifests(&suite);
    let config = Config::parse(yaml).unwrap();
    let (_, _, argv) =
        resolve_for_version(&config, &config.packages[0], root.path(), version).unwrap();
    (argv, root.path().display().to_string())
}

#[test]
fn a_bun_candidate_uploads_under_its_prerelease_tag() {
    let (argv, root) = upload_at(
        indoc! {"
            packages:
              - name: web
                path: web/package.json
        "},
        "1.3.0-rc.1",
    );
    assert_eq!(
        argv,
        [
            "bun",
            "publish",
            "--tolerate-republish",
            "--cwd",
            &format!("{root}/web"),
            "--access",
            "public",
            "--tag",
            "rc",
        ]
    );
}

#[test]
fn a_cargo_candidate_uploads_with_its_usual_argv() {
    let (argv, root) = upload_at(
        indoc! {"
            packages:
              - name: demo
                path: demo/Cargo.toml
        "},
        "0.8.0-rc.1",
    );
    assert_eq!(
        argv,
        [
            "cargo",
            "publish",
            "--locked",
            "--manifest-path",
            &format!("{root}/demo/Cargo.toml"),
        ]
    );
}

#[test]
fn a_command_candidate_uploads_with_its_usual_argv() {
    let (argv, _) = upload_at(
        indoc! {"
            packages:
              - name: demo
                path: demo/Cargo.toml
                publish: [goreleaser, release]
        "},
        "0.8.0-rc.1",
    );
    assert_eq!(argv, ["goreleaser", "release"]);
}

#[test]
fn a_stable_bun_version_has_no_tag() {
    let (argv, _) = upload_at(
        indoc! {"
            packages:
              - name: web
                path: web/package.json
        "},
        "1.3.0",
    );
    assert!(!argv.iter().any(|part| part == "--tag"), "{argv:?}");
}

#[test]
fn the_tag_is_the_first_prerelease_identifier() {
    assert_eq!(super::prerelease_tag("0.8.2-rc.1").as_deref(), Some("rc"));
    assert_eq!(super::prerelease_tag("1.0.0-beta").as_deref(), Some("beta"));
    assert_eq!(super::prerelease_tag("0.8.2"), None);
    assert_eq!(super::prerelease_tag("not a version"), None);
}

/// A first identifier the `prerelease` setting would refuse never becomes
/// the tag: npm refuses a range such as `0`, `x` or `v1`, and `latest` is
/// every plain install's.
#[rstest]
#[case::zero("1.0.0-0")]
#[case::numeric("2.0.0-1.rc")]
#[case::lower_x("1.0.0-x.1")]
#[case::upper_x("1.0.0-X.1")]
#[case::latest("1.0.0-latest.1")]
#[case::v_prefix("1.0.0-v1.1")]
#[case::uppercase_rc("1.0.0-RC.1")]
fn a_prerelease_with_an_unusable_tag_uploads_under_next(#[case] version: &str) {
    assert_eq!(
        super::prerelease_tag(version).as_deref(),
        Some("next"),
        "{version}"
    );
}

/// An empty upload command means release-only, so only `publisher: none`
/// may produce one.
#[test]
fn only_none_renders_an_empty_command() {
    let config = Config::parse(indoc! {"
        packages:
          - name: quiet
            path: Cargo.toml
            publisher: none
          - name: empty
            path: Cargo.toml
            publish: []
    "})
    .unwrap();
    let root = Path::new("");
    let (label, _, argv) = resolve(&config, &config.packages[0], root).unwrap();
    assert_eq!(label, "release only");
    assert_eq!(argv, Vec::<String>::new());
    let error = resolve(&config, &config.packages[1], root).unwrap_err();
    assert!(
        format!("{error:#}").contains("renders an empty command"),
        "{error:#}"
    );
}

/// A Go module is fetched from its tag. A `VERSION` file or a marker line
/// names no registry. With no publisher declared, each releases on GitHub
/// only. A publisher the package names still wins.
#[test]
fn version_sources_with_no_registry_release_on_github_only() {
    let config = Config::parse(indoc! {"
        packages:
          - name: lib
            path: go.mod
          - name: tool
            path: tools/go.mod
            publish: [goreleaser, release]
          - name: templates
            path: VERSION
          - name: ci
            path: ci.yml
            marker: true
          - name: sample
            path: sample/Cargo.toml
            marker: true
    "})
    .unwrap();
    let (label, _, _) = resolve(&config, &config.packages[3], Path::new("")).unwrap();
    assert_eq!(label, "release only");
    let (label, _, _) = resolve(&config, &config.packages[4], Path::new("")).unwrap();
    assert_eq!(label, "release only");
    let (label, _, argv) = resolve(&config, &config.packages[0], Path::new("")).unwrap();
    assert_eq!((label.as_str(), argv.len()), ("release only", 0));
    let (label, _, argv) = resolve(&config, &config.packages[2], Path::new("")).unwrap();
    assert_eq!((label.as_str(), argv.len()), ("release only", 0));
    let (_, _, argv) = resolve(&config, &config.packages[1], Path::new("")).unwrap();
    assert_eq!(argv, ["goreleaser", "release"]);
    assert_eq!(
        registry_check(&config, &config.packages[0], Path::new("."), "0.1.0").unwrap(),
        Check::Unchecked
    );
    let error = Config::parse(indoc! {"
        packages:
          - name: lib
            path: go.mod
            registry: proxy
    "})
    .expect_err("a registry nothing reads");
    assert!(
        format!("{error:#}").contains("publisher: none"),
        "{error:#}"
    );
}

fn checks(yaml: &str) -> Vec<Check> {
    let suite = Suite::new("publisher-checks");
    let root = suite.scenario("manifests");
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.4.6"
        "#},
    );
    root.file("package.json", r#"{"name": "@acme/web"}"#);
    let config = Config::parse(yaml).unwrap();
    config
        .packages
        .iter()
        .map(|spec| registry_check(&config, spec, root.path(), "0.4.6").unwrap())
        .collect()
}

#[test]
fn stock_cargo_bound_for_crates_io_reads_the_index() {
    let found = checks(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
    "});
    assert_eq!(
        found,
        [Check::CratesIo {
            name: "demo".into()
        }]
    );
}

#[test]
fn an_overridden_cargo_publisher_has_no_check() {
    let found = checks(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish:
              - cargo
              - publish
          - name: elsewhere
            path: Cargo.toml
            registry: my-registry
          - name: quiet
            path: Cargo.toml
            publisher: none
    "});
    assert_eq!(found, vec![Check::Unchecked; 3]);
}

/// A bun package's own upload command may name another registry, so the
/// stock `bun pm view` query would ask the wrong one.
#[test]
fn an_overridden_bun_publisher_has_no_check() {
    let found = checks(indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              - npm
              - publish
              - --registry
              - https://registry.example.com
    "});
    assert_eq!(found, vec![Check::Unchecked]);
}

#[test]
fn a_package_query_wins_and_an_empty_one_turns_the_check_off() {
    let found = checks(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            query:
              - registry-cli
              - '{name}@{version}'
          - name: off
            path: Cargo.toml
            query: []
    "});
    let Check::Query { argv, dir: _ } = &found[0] else {
        panic!("expected a query, got {:?}", found[0]);
    };
    assert_eq!(argv, &["registry-cli", "demo@0.4.6"]);
    assert_eq!(found[1], Check::Unchecked);
}

#[test]
fn stock_bun_queries_the_registry() {
    let found = checks(indoc! {"
        packages:
          - name: web
            path: package.json
            publisher: bun
    "});
    assert_eq!(
        found,
        vec![Check::Npm {
            registry: "https://registry.npmjs.org".into(),
            name: "@acme/web".into(),
        }]
    );
}

#[test]
fn a_bun_query_asks_the_registry_the_upload_goes_to() {
    let found = checks(indoc! {"
        packages:
          - name: web
            path: package.json
            publisher: bun
            registry: github
    "});
    assert_eq!(
        found,
        vec![Check::Npm {
            registry: "https://npm.pkg.github.com".into(),
            name: "@acme/web".into(),
        }]
    );
}

#[test]
fn a_declared_query_runs_as_written() {
    let found = checks(indoc! {"
        packages:
          - name: web
            path: package.json
            publisher: bun
            registry: github
            query:
              - registry-cli
              - view
              - '{name}'
              - --from
              - '{registry}'
    "});
    let Check::Query { argv, dir: _ } = &found[0] else {
        panic!("expected a query, got {:?}", found[0]);
    };
    assert_eq!(
        argv,
        &[
            "registry-cli",
            "view",
            "@acme/web",
            "--from",
            "https://npm.pkg.github.com"
        ]
    );
}

#[test]
fn the_index_is_asked_for_the_manifest_name_not_the_label() {
    let found = checks(indoc! {"
        packages:
          - name: label
            path: Cargo.toml
    "});
    assert_eq!(
        found,
        [Check::CratesIo {
            name: "demo".into()
        }]
    );
}

/// A tree whose manifests cover each way a package can publish.
fn manifests(suite: &Suite) -> Root<'_> {
    let root = suite.scenario("manifests");
    let crate_toml = |name: &str, publish: &str| {
        formatdoc! {r#"
            [package]
            name = "{name}"
            version = "0.1.0"
            {publish}
        "#}
    };
    for name in ["quiet", "demo", "listed"] {
        root.file(format!("{name}/Cargo.toml"), crate_toml(name, ""));
    }
    root.file("named/Cargo.toml", crate_toml("named", "publish = false"));
    root.file(
        "private/Cargo.toml",
        crate_toml("private", "publish = false"),
    );
    root.file("closed/Cargo.toml", crate_toml("closed", "publish = []"));
    root.file("web/package.json", r#"{"name": "web"}"#);
    root.file(
        "secret/package.json",
        r#"{"name": "secret", "private": true}"#,
    );
    root.file(
        "kin/Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["member"]

            [workspace.package]
            publish = false
        "#},
    );
    root.file(
        "kin/member/Cargo.toml",
        indoc! {r#"
            [package]
            name = "member"
            version = "0.1.0"
            publish.workspace = true
        "#},
    );
    root
}
