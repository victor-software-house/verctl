//! Package publish upload resolution and workspace member ordering.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use verctl_core::config::{Config, PackageSpec};
pub use verctl_core::publisher_spec::*;
use verctl_core::{graph, members};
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
/// in `Cargo.toml`, `name` in `package.json`). The label `.config/ver.toml`
/// gives the package is unused.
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
        Publisher::Cargo { recipe, options: _ } => ("cargo", recipe),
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
        Publisher::ReleaseOnly | Publisher::Command { name: _, recipe: _ } => Ok(Check::Unchecked),
        Publisher::Cargo {
            recipe: _,
            options: _,
        } => {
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
        Publisher::Bun { recipe } => recipe.query.as_ref().map_or_else(
            || Ok(Check::Unchecked),
            |argv| {
                query_check(
                    recipe,
                    argv,
                    spec,
                    &manifest,
                    version,
                    ExtraArgs::StockQuery,
                )
            },
        ),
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
    /// Other published members of the same workspace that this upload depends
    /// on; empty for standalone packages and workspace leaf members.
    pub workspace_deps: Vec<String>,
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
        Publisher::of(config, spec, root)?.workspace(config, spec, root)?
    else {
        let workspace_deps = if config.packages.len() > 1
            && manifest.file_name() == Some(OsStr::new("Cargo.toml"))
            && manifest.is_file()
        {
            let canonical = manifest.canonicalize().unwrap_or_else(|_| manifest.clone());
            graph::cargo_package_deps(config, root)?
                .remove(&canonical)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        return Ok(vec![Upload {
            name: entry.name.clone(),
            version: entry.version.clone(),
            manifest,
            check: registry_check(config, spec, root, &entry.version)?,
            argv: entry.argv.clone(),
            workspace_deps,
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
                workspace_deps: member.workspace_deps,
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

#[cfg(test)]
mod tests;
