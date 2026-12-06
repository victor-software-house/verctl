use std::path::Path;

use indoc::indoc;
use verctl_core::config::{Config, PublishOptions};
use verctl_registry::Check;
use verctl_test_support::{Root, Suite};

use super::super::{
    NpmAccess, NpmAuth, NpmPacker, NpmProvenance, PublisherSpec, resolve, resolve_for_version,
    uploads,
};
use super::{super as parent, checks, manifests};
use crate::publish;

/// A virtual workspace with one library member and one tool crate.
fn workspace(suite: &Suite) -> Root<'_> {
    let root = suite.scenario("workspace");
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["core", "xtask"]

            [workspace.package]
            version = "0.0.2"
            edition = "2024"
        "#},
    );
    root.file(
        "core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-core"
            version.workspace = true
            edition.workspace = true
        "#},
    );
    root.file("core/src/lib.rs", "");
    root.file(
        "xtask/Cargo.toml",
        indoc! {r#"
            [package]
            name = "xtask"
            version = "0.1.0"
            edition.workspace = true
            publish = false
        "#},
    );
    root.file("xtask/src/main.rs", "fn main() {}");
    root
}

fn uploads_for(yaml: &str, root: &Path) -> Vec<parent::Upload> {
    let config = Config::parse(yaml).unwrap();
    let spec = &config.packages[0];
    let (label, noun, argv) = resolve(&config, spec, root).unwrap();
    let entry = publish::Entry {
        name: spec.name.clone(),
        version: "0.0.2".into(),
        noun,
        label,
        argv,
    };
    uploads(&config, spec, root, &entry).unwrap()
}

#[test]
fn a_virtual_workspace_uploads_each_member_against_the_index() {
    let suite = Suite::new("publisher-workspace");
    let root = workspace(&suite);
    let found = uploads_for(
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
        root.path(),
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name, "demo-core");
    assert_eq!(found[0].version, "0.0.2");
    assert_eq!(
        found[0].check,
        Check::CratesIo {
            name: "demo-core".into()
        }
    );
    assert_eq!(
        found[0].argv[found[0].argv.len() - 2..],
        ["--package", "demo-core"]
    );
}

#[test]
fn an_overridden_workspace_upload_stays_one_command() {
    let suite = Suite::new("publisher-workspace-override");
    let root = workspace(&suite);
    let found = uploads_for(
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publish:
                  - cargo
                  - publish
                  - --workspace
        "},
        root.path(),
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name, "demo");
    assert_eq!(found[0].argv, ["cargo", "publish", "--workspace"]);
    assert_eq!(found[0].check, Check::Unchecked);
}

#[test]
fn custom_argv_is_the_whole_recipe() {
    let mut spec = PublisherSpec::default();
    spec.noun = Some("wheel".into());
    spec.argv = Some(vec!["uv".into(), "publish".into()]);
    let (noun, argv) = spec
        .render("uv", Path::new("pyproject.toml"), None)
        .unwrap();
    assert_eq!(noun, "wheel");
    assert_eq!(argv, ["uv", "publish"]);
}

fn cargo_options(json: &str) -> Result<parent::CargoPublish, String> {
    let written: PublishOptions = serde_json::from_str(json).unwrap();
    parent::CargoPublish::read("demo", Some(&written))
}

#[test]
fn cargo_verifies_unless_told_not_to() {
    assert!(parent::CargoPublish::read("demo", None).unwrap().verify);
    assert!(cargo_options(r#"{"verify": true}"#).unwrap().verify);
    assert!(!cargo_options(r#"{"verify": false}"#).unwrap().verify);
    assert_eq!(
        cargo_options(r#"{"verify": "no"}"#).unwrap_err(),
        r#"package "demo": publish.verify is true or false"#
    );
    assert_eq!(
        cargo_options(r#"{"allow_dirty": true}"#).unwrap_err(),
        r#"package "demo": cargo has no publish option "allow_dirty"; its options are: verify"#
    );
}

/// One line per publisher, so a table of packages reads as one list.
fn shape(publisher: &parent::Publisher) -> String {
    match publisher {
        parent::Publisher::ReleaseOnly => "release only".into(),
        parent::Publisher::Cargo { options, recipe: _ } if options.verify => "cargo".into(),
        parent::Publisher::Cargo {
            recipe: _,
            options: _,
        } => "cargo, no verify".into(),
        parent::Publisher::Npm {
            packer,
            recipe: _,
            options: _,
        } => packer.as_str().to_owned(),
        parent::Publisher::Command { name, recipe: _ } => format!("command {name}"),
    }
}

fn resolved_shapes(config: &Config, root: &Path) -> Vec<String> {
    config
        .packages
        .iter()
        .map(|spec| shape(&parent::Publisher::of(config, spec, root).unwrap()))
        .collect()
}

#[test]
fn each_resolution_step_picks_one_publisher() {
    let suite = Suite::new("publisher-resolution");
    let root = manifests(&suite);
    let config =
        Config::parse(&verctl_test_support::fixture!("publisher/resolution.yaml").text()).unwrap();
    assert_eq!(
        resolved_shapes(&config, root.path()),
        [
            "release only",
            "cargo",
            "cargo, no verify",
            "bun",
            "release only",
            "command cargo",
            "release only",
            "release only",
            "release only",
            "release only",
        ]
    );
}

#[test]
fn a_publishers_entry_with_its_own_argv_is_a_command() {
    let suite = Suite::new("publisher-command");
    let root = manifests(&suite);
    let config = Config::parse(indoc! {"
        publishers:
          bun:
            argv: [npm, publish]
        packages:
          - name: web
            path: web/package.json
          - name: secret
            path: secret/package.json
    "})
    .unwrap();
    assert_eq!(
        resolved_shapes(&config, root.path()),
        ["command bun", "command bun"]
    );
}

/// The plan refuses the conflict. `check`, which may read it from a
/// merge-base config, still finds that the package does not publish.
#[test]
fn options_beside_a_manifest_that_opts_out_fail_the_plan_only() {
    let suite = Suite::new("publisher-opt-out");
    let root = manifests(&suite);
    let config = Config::parse(indoc! {"
        packages:
          - name: private
            path: private/Cargo.toml
            publish:
              verify: false
    "})
    .unwrap();
    let error = parent::Publisher::of(&config, &config.packages[0], root.path()).unwrap_err();
    assert_eq!(
        error.to_string(),
        r#"package "private" does not publish: Cargo.toml sets publish = false; remove its publish and registry, or the manifest key"#
    );
    let check =
        parent::Publisher::of_in(&config, &config.packages[0], root.path(), root.path()).unwrap();
    assert_eq!(shape(&check), "release only");
}

#[test]
fn a_crate_ci_already_packed_skips_the_verify_build() {
    let suite = Suite::new("publisher-no-verify");
    let root = manifests(&suite);
    let config = Config::parse(indoc! {"
        packages:
          - name: demo
            path: demo/Cargo.toml
            publish:
              verify: false
          - name: listed
            path: listed/Cargo.toml
            registry: internal
            publish:
              verify: false
          - name: quiet
            path: quiet/Cargo.toml
    "})
    .unwrap();
    let (label, _, argv) = resolve(&config, &config.packages[0], root.path()).unwrap();
    assert_eq!(label, "cargo, no verify");
    assert_eq!(argv.last().map(String::as_str), Some("--no-verify"));
    let (label, _, _) = resolve(&config, &config.packages[1], root.path()).unwrap();
    assert_eq!(label, "cargo internal, no verify");
    let (label, _, argv) = resolve(&config, &config.packages[2], root.path()).unwrap();
    assert_eq!(label, "cargo");
    assert!(!argv.iter().any(|part| part == "--no-verify"), "{argv:?}");
}

#[test]
fn options_keep_the_registry_check() {
    let found = checks(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish:
              verify: false
    "});
    assert_eq!(
        found,
        [Check::CratesIo {
            name: "demo".into()
        }]
    );
}

#[test]
fn options_reach_every_member() {
    let suite = Suite::new("publisher-options-members");
    let root = workspace(&suite);
    let found = uploads_for(
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publish:
                  verify: false
        "},
        root.path(),
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].check,
        Check::CratesIo {
            name: "demo-core".into()
        }
    );
    assert_eq!(
        found[0].argv[found[0].argv.len() - 3..],
        ["--no-verify", "--package", "demo-core"]
    );
}

#[test]
fn bun_options_and_publish_config_resolve_direct_npm_upload() {
    let suite = Suite::new("publisher-bun-npm-upload");
    let root = suite.scenario("bun-direct");
    root.file(
        "package.json",
        indoc! {r#"
            {
              "name": "@acme/pkg",
              "version": "1.2.0-rc.1",
              "publishConfig": {
                "registry": "https://npm.pkg.github.com",
                "access": "restricted"
              }
            }
        "#},
    );
    let config = Config::parse(indoc! {"
        packages:
          - name: pkg
            path: package.json
            publish:
              auth: oidc
              access: public
    "})
    .unwrap();
    let (label, _, argv) =
        resolve_for_version(&config, &config.packages[0], root.path(), "1.2.0-rc.1").unwrap();
    assert_eq!(label, "bun, access public, auth oidc");
    assert_eq!(&argv[argv.len() - 2..], ["--tag", "rc"]);

    let entry = publish::Entry {
        name: "pkg".into(),
        label,
        noun: "package".into(),
        version: "1.2.0-rc.1".into(),
        argv,
    };
    let found = uploads(&config, &config.packages[0], root.path(), &entry).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "@acme/pkg");
    assert_eq!(
        found[0].check,
        Check::Npm {
            registry: "https://npm.pkg.github.com".into(),
            name: "@acme/pkg".into(),
        }
    );
    let npm = found[0].npm.as_ref().expect("direct npm target");
    assert_eq!(npm.packer, NpmPacker::Bun);
    assert_eq!(npm.registry, "https://npm.pkg.github.com");
    assert_eq!(npm.access, NpmAccess::Public);
    assert_eq!(npm.auth, NpmAuth::Oidc);
    assert_eq!(npm.provenance, NpmProvenance::Auto);
    assert_eq!(npm.dist_tag, "rc");
}

#[test]
fn npm_packer_auto_detects_lockfiles_and_accepts_explicit_publishers() {
    let suite = Suite::new("publisher-npm-packers");
    for (lockfile, expected) in [
        ("pnpm-lock.yaml", NpmPacker::Pnpm),
        ("yarn.lock", NpmPacker::Yarn),
        ("package-lock.json", NpmPacker::Npm),
        ("bun.lock", NpmPacker::Bun),
    ] {
        let root = suite.scenario(expected.as_str());
        root.file(
            "package.json",
            r#"{"name": "@acme/pkg", "version": "1.0.0"}"#,
        );
        root.file(lockfile, "");
        let config = Config::parse(indoc! {"
            packages:
              - name: pkg
                path: package.json
                publish:
                  provenance: true
        "})
        .unwrap();
        let (label, _, argv) =
            resolve_for_version(&config, &config.packages[0], root.path(), "1.0.0").unwrap();
        assert_eq!(label, format!("{}, provenance", expected.as_str()));
        assert_eq!(
            argv.first().map(String::as_str),
            Some(expected.as_str()),
            "inferred recipe argv must match lockfile packer"
        );
        let entry = publish::Entry {
            name: "pkg".into(),
            label,
            noun: "package".into(),
            version: "1.0.0".into(),
            argv,
        };
        let found = uploads(&config, &config.packages[0], root.path(), &entry).unwrap();
        let npm = found[0].npm.as_ref().expect("direct npm upload");
        assert_eq!(npm.packer, expected);
        assert_eq!(npm.provenance, NpmProvenance::Always);
    }
}
