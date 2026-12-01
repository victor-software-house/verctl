//! Package publish upload resolution and workspace member ordering.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use verctl_core::config::{Config, PackageSpec};
use verctl_core::members;
pub use verctl_core::publisher_spec::*;
use verctl_registry::{self as registry, CargoEnv, CargoTarget, Check};

use crate::publish;

/// How `release` decides whether `version` of a package is already on its
/// registry.
///
/// A package's own `query` wins, then its `publishers` entry's, and an empty
/// one turns the check off. Otherwise [`Publisher::Cargo`] bound for crates.io
/// is read from the sparse index, [`Publisher::Bun`] runs its stock query,
/// and [`Publisher::Command`] has no check.
///
/// The registry is asked for the name the manifest declares (`package.name`
/// in `Cargo.toml`, `name` in `package.json`). The label `.ctl/ver.yaml` gives
/// the package is unused.
///
/// A stock query takes the recipe's registry or config arguments, so it
/// targets the registry the upload goes to. A declared query runs as written.
/// It uses `{registry}` and `{config}` to place those arguments itself.
///
/// # Errors
///
/// Returns an error when [`Publisher::of`] fails, or when the manifest cannot
/// be read or parsed, or names no package.
pub fn registry_check(
    config: &Config,
    spec: &PackageSpec,
    root: &Path,
    version: &str,
) -> Result<Check> {
    let publisher = Publisher::of(config, spec, root)?;
    let (name, recipe) = match &publisher {
        Publisher::ReleaseOnly => return Ok(Check::Unchecked),
        Publisher::Cargo { recipe, .. } => ("cargo", recipe),
        Publisher::Bun { recipe } => ("bun", recipe),
        Publisher::Command { name, recipe } => (name.as_str(), recipe),
    };
    let manifest = root.join(&spec.path);
    let declared = spec.query.as_ref().or_else(|| {
        config
            .publishers
            .get(name)
            .and_then(|over| over.query.as_ref())
    });
    if let Some(argv) = declared {
        return query_check(recipe, argv, spec, &manifest, version, ExtraArgs::Nothing);
    }
    match &publisher {
        Publisher::ReleaseOnly | Publisher::Command { .. } => Ok(Check::Unchecked),
        Publisher::Cargo { .. } => {
            let target = registry::cargo_target(
                spec.registry.as_deref(),
                &manifest,
                root,
                &CargoEnv::from_env(),
            )?;
            Ok(match target {
                CargoTarget::CratesIo => Check::CratesIo {
                    name: manifest_name(&manifest)?,
                },
                CargoTarget::Other | CargoTarget::Unknown => Check::Unchecked,
            })
        }
        Publisher::Bun { recipe } => match &recipe.query {
            Some(argv) => query_check(
                recipe,
                argv,
                spec,
                &manifest,
                version,
                ExtraArgs::StockQuery,
            ),
            None => Ok(Check::Unchecked),
        },
    }
}

/// One upload `release` runs: a package, or one member of a workspace package.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Upload {
    /// The package name, or the member's crate name.
    pub name: String,
    /// The version it uploads.
    pub version: String,
    /// Its manifest.
    pub manifest: PathBuf,
    /// The upload command.
    pub argv: Vec<String>,
    /// How `release` checks whether the version is already published.
    pub check: Check,
}

/// The uploads that publish `entry`, in the order they run.
///
/// A workspace package (see [`workspace_members`]) runs one
/// `cargo publish --package <member>` per member that publishes, in
/// dependency order. Each carries the package's cargo options and is checked
/// against its own target. Any other package runs its one upload command
/// under [`registry_check`].
///
/// # Errors
///
/// Returns an error when [`workspace_members`] or [`registry_check`] fails.
pub fn uploads(
    config: &Config,
    spec: &PackageSpec,
    root: &Path,
    entry: &publish::Entry,
) -> Result<Vec<Upload>> {
    let manifest = root.join(&spec.path);
    let Some((recipe, options, members)) =
        workspace(&Publisher::of(config, spec, root)?, config, spec, root)?
    else {
        return Ok(vec![Upload {
            name: entry.name.clone(),
            version: entry.version.clone(),
            manifest,
            check: registry_check(config, spec, root, &entry.version)?,
            argv: entry.argv.clone(),
        }]);
    };
    let (_, mut base) = recipe.render("cargo", &manifest, spec.registry.as_deref())?;
    base.extend(options.args().iter().map(|part| (*part).to_owned()));
    let env = CargoEnv::from_env();
    Ok(members
        .into_iter()
        .map(|member| {
            let mut argv = base.clone();
            argv.extend(["--package".to_owned(), member.name.clone()]);
            let target = registry::cargo_member_target(
                spec.registry.as_deref(),
                member.publish.as_deref(),
                root,
                &env,
            );
            let check = match target {
                CargoTarget::CratesIo => Check::CratesIo {
                    name: member.name.clone(),
                },
                CargoTarget::Other | CargoTarget::Unknown => Check::Unchecked,
            };
            Upload {
                name: member.name,
                version: member.version,
                manifest: member.manifest,
                argv,
                check,
            }
        })
        .collect())
}

/// The members a workspace package publishes, in publish order, or `None`
/// when the package is not one.
///
/// A workspace package:
///
/// - resolves to [`Publisher::Cargo`], so nothing replaces its upload command;
/// - declares no `query`, on the package or on `publishers.cargo`;
/// - points `path` at a virtual workspace manifest, whose root names no crate
///   to publish.
///
/// Declaring `publish` as a list on the package runs that one command
/// instead. `publish` options keep the package a workspace.
///
/// # Errors
///
/// Returns an error when [`Publisher::of`] fails, when the manifest cannot be
/// read or parsed, or when [`members::members`] fails.
pub fn workspace_members(
    config: &Config,
    spec: &PackageSpec,
    root: &Path,
) -> Result<Option<Vec<members::Member>>> {
    Publisher::of(config, spec, root)?.members(config, spec, root)
}

impl Publisher {
    /// The members this publisher uploads one by one, in publish order, or
    /// `None` when it uploads the package as one; see [`workspace_members`].
    ///
    /// # Errors
    ///
    /// Returns an error when the manifest cannot be read or parsed, or when
    /// [`members::members`] fails.
    pub fn members(
        &self,
        config: &Config,
        spec: &PackageSpec,
        root: &Path,
    ) -> Result<Option<Vec<members::Member>>> {
        Ok(workspace(self, config, spec, root)?.map(|(_, _, members)| members))
    }
}

/// A workspace package's cargo recipe, its options, and its members; see
/// [`workspace_members`].
fn workspace(
    publisher: &Publisher,
    config: &Config,
    spec: &PackageSpec,
    root: &Path,
) -> Result<Option<(PublisherSpec, CargoPublish, Vec<members::Member>)>> {
    let Publisher::Cargo { recipe, options } = publisher else {
        return Ok(None);
    };
    let declares_query = spec.query.is_some()
        || config
            .publishers
            .get("cargo")
            .is_some_and(|over| over.query.is_some());
    let manifest = root.join(&spec.path);
    if declares_query || !members::is_virtual(&manifest)? {
        return Ok(None);
    }
    Ok(Some((
        recipe.clone(),
        *options,
        members::members(&manifest)?,
    )))
}

/// A query check whose `{name}` is the name the manifest declares, read only
/// when the query uses it. A `Cargo.toml` or `package.json` must name its
/// package, since asking for the label instead could find another package;
/// any other manifest (`pyproject.toml`, a directory) uses the label.
fn query_check(
    publisher: &PublisherSpec,
    argv: &[String],
    spec: &PackageSpec,
    manifest: &Path,
    version: &str,
    appended: ExtraArgs,
) -> Result<Check> {
    if argv.is_empty() {
        return Ok(Check::Unchecked);
    }
    let readable = matches!(
        manifest.file_name().and_then(|name| name.to_str()),
        Some("Cargo.toml" | "package.json")
    );
    let name = if readable && argv.iter().any(|part| part.contains("{name}")) {
        manifest_name(manifest)?
    } else {
        spec.name.clone()
    };
    let extra = [("name", name), ("version", version.to_owned())];
    Ok(Check::Query {
        argv: publisher.assemble(argv, manifest, spec.registry.as_deref(), &extra, appended)?,
        dir: package_dir(manifest).to_path_buf(),
    })
}

/// The package name a manifest declares: `package.name` in `Cargo.toml`,
/// `name` in `package.json`, which is the name the registry lists it under.
fn manifest_name(manifest: &Path) -> Result<String> {
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let name = if manifest
        .file_name()
        .is_some_and(|name| name == "package.json")
    {
        serde_json::from_str::<serde_json::Value>(&raw)
            .with_context(|| manifest.display().to_string())?
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    } else {
        raw.parse::<toml_edit::DocumentMut>()
            .with_context(|| manifest.display().to_string())?
            .get("package")
            .and_then(|package| package.get("name"))
            .and_then(toml_edit::Item::as_str)
            .map(str::to_owned)
    };
    name.with_context(|| format!("{} names no package", manifest.display()))
}

fn stock_publisher_for_file(file_name: &str) -> Option<&'static str> {
    match file_name {
        "Cargo.toml" => Some("cargo"),
        "package.json" => Some("bun"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use indoc::{formatdoc, indoc};
    use verctl_core::config::{Config, PublishOptions};
    use verctl_registry::Check;

    use super::{PublisherSpec, expand, registry_check, resolve, resolve_for_version};
    use crate::publish;

    fn words(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_owned()).collect()
    }

    #[test]
    fn a_misspelt_placeholder_fails_instead_of_dropping_its_argument() {
        let ctx = BTreeMap::from([("dir", "pkg".to_owned())]);
        let error = expand(&words(&["publish", "--registry", "{registr}"]), &ctx)
            .unwrap_err()
            .to_string();
        assert!(error.contains("{registr}"), "{error}");
        assert!(error.contains("{dir}"), "{error}");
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
        let root = manifests();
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
    #[test]
    fn a_prerelease_with_an_unusable_tag_uploads_under_next() {
        for version in [
            "1.0.0-0",
            "2.0.0-1.rc",
            "1.0.0-x.1",
            "1.0.0-X.1",
            "1.0.0-latest.1",
            "1.0.0-v1.1",
            "1.0.0-RC.1",
        ] {
            assert_eq!(
                super::prerelease_tag(version).as_deref(),
                Some("next"),
                "{version}"
            );
        }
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
        let root = tempfile::TempDir::new().unwrap();
        fs::write(
            root.path().join("Cargo.toml"),
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.4.6"
            "#},
        )
        .unwrap();
        fs::write(root.path().join("package.json"), r#"{"name": "@acme/web"}"#).unwrap();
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
        let Check::Query { argv, .. } = &found[0] else {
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
        let Check::Query { argv, .. } = &found[0] else {
            panic!("expected a query, got {:?}", found[0]);
        };
        assert_eq!(argv, &["bun", "pm", "view", "@acme/web@0.4.6", "version"]);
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
        let Check::Query { argv, .. } = &found[0] else {
            panic!("expected a query, got {:?}", found[0]);
        };
        assert_eq!(
            argv,
            &[
                "bun",
                "pm",
                "view",
                "@acme/web@0.4.6",
                "version",
                "--registry",
                "https://npm.pkg.github.com",
            ]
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
        let Check::Query { argv, .. } = &found[0] else {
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

    /// A virtual workspace with one library member and one tool crate.
    fn workspace() -> tempfile::TempDir {
        let root = tempfile::TempDir::new().unwrap();
        let write = |path: &str, body: &str| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        };
        write(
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
        write(
            "core/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-core"
                version.workspace = true
                edition.workspace = true
            "#},
        );
        write("core/src/lib.rs", "");
        write(
            "xtask/Cargo.toml",
            indoc! {r#"
                [package]
                name = "xtask"
                version = "0.1.0"
                edition.workspace = true
                publish = false
            "#},
        );
        write("xtask/src/main.rs", "fn main() {}");
        root
    }

    fn uploads_for(yaml: &str, root: &Path) -> Vec<super::Upload> {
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
        super::uploads(&config, spec, root, &entry).unwrap()
    }

    #[test]
    fn a_virtual_workspace_uploads_each_member_against_the_index() {
        let root = workspace();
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
        let root = workspace();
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
        let spec = PublisherSpec {
            noun: Some("wheel".into()),
            argv: Some(vec!["uv".into(), "publish".into()]),
            ..PublisherSpec::default()
        };
        let (noun, argv) = spec
            .render("uv", Path::new("pyproject.toml"), None)
            .unwrap();
        assert_eq!(noun, "wheel");
        assert_eq!(argv, ["uv", "publish"]);
    }

    fn cargo_options(json: &str) -> Result<super::CargoPublish, String> {
        let written: PublishOptions = serde_json::from_str(json).unwrap();
        super::CargoPublish::read("demo", Some(&written))
    }

    #[test]
    fn cargo_verifies_unless_told_not_to() {
        assert!(super::CargoPublish::read("demo", None).unwrap().verify);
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
    fn shape(publisher: &super::Publisher) -> String {
        match publisher {
            super::Publisher::ReleaseOnly => "release only".into(),
            super::Publisher::Cargo { options, .. } if options.verify => "cargo".into(),
            super::Publisher::Cargo { .. } => "cargo, no verify".into(),
            super::Publisher::Bun { .. } => "bun".into(),
            super::Publisher::Command { name, .. } => format!("command {name}"),
        }
    }

    /// A tree whose manifests cover each way a package can publish.
    fn manifests() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let crate_toml = |name: &str, publish: &str| {
            formatdoc! {r#"
                [package]
                name = "{name}"
                version = "0.1.0"
                {publish}
            "#}
        };
        for name in ["quiet", "demo", "listed"] {
            write(&format!("{name}/Cargo.toml"), &crate_toml(name, ""));
        }
        write("named/Cargo.toml", &crate_toml("named", "publish = false"));
        write(
            "private/Cargo.toml",
            &crate_toml("private", "publish = false"),
        );
        write("closed/Cargo.toml", &crate_toml("closed", "publish = []"));
        write("web/package.json", r#"{"name": "web"}"#);
        write(
            "secret/package.json",
            r#"{"name": "secret", "private": true}"#,
        );
        write(
            "kin/Cargo.toml",
            indoc! {r#"
                [workspace]
                members = ["member"]

                [workspace.package]
                publish = false
            "#},
        );
        write(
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

    #[test]
    fn each_resolution_step_picks_one_publisher() {
        let root = manifests();
        let config = Config::parse(indoc! {"
            packages:
              - name: quiet
                path: quiet/Cargo.toml
                publisher: none
              - name: named
                path: named/Cargo.toml
                publisher: cargo
              - name: demo
                path: demo/Cargo.toml
                publish:
                  verify: false
              - name: web
                path: web/package.json
              - name: lib
                path: go.mod
              - name: listed
                path: listed/Cargo.toml
                publish: [cargo, publish, --workspace]
              - name: private
                path: private/Cargo.toml
              - name: closed
                path: closed/Cargo.toml
              - name: member
                path: kin/member/Cargo.toml
              - name: secret
                path: secret/package.json
        "})
        .unwrap();
        let found: Vec<String> = config
            .packages
            .iter()
            .map(|spec| shape(&super::Publisher::of(&config, spec, root.path()).unwrap()))
            .collect();
        assert_eq!(
            found,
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
        let root = manifests();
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
        let found: Vec<String> = config
            .packages
            .iter()
            .map(|spec| shape(&super::Publisher::of(&config, spec, root.path()).unwrap()))
            .collect();
        assert_eq!(found, ["command bun", "command bun"]);
    }

    /// The plan refuses the conflict. `check`, which may read it from a
    /// merge-base config, still finds that the package does not publish.
    #[test]
    fn options_beside_a_manifest_that_opts_out_fail_the_plan_only() {
        let root = manifests();
        let config = Config::parse(indoc! {"
            packages:
              - name: private
                path: private/Cargo.toml
                publish:
                  verify: false
        "})
        .unwrap();
        let error = super::Publisher::of(&config, &config.packages[0], root.path()).unwrap_err();
        assert_eq!(
            error.to_string(),
            r#"package "private" does not publish: Cargo.toml sets publish = false; remove its publish and registry, or the manifest key"#
        );
        let check = super::Publisher::of_in(&config, &config.packages[0], root.path(), root.path())
            .unwrap();
        assert_eq!(shape(&check), "release only");
    }

    #[test]
    fn a_crate_ci_already_packed_skips_the_verify_build() {
        let root = manifests();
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
        let root = workspace();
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
}
