//! Package publish upload resolution and workspace member ordering.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use bok::Builder;
use serde_json::Value;
use toml_edit::Item;
pub use verctl_core::publisher_spec::*;
use verctl_core::{
    config::{Config, PackageSpec},
    members,
};
use verctl_registry::{self as registry, CargoEnv, CargoTarget, Check, npm::NPM_REGISTRY};

use crate::publish;

/// How `release` decides whether `version` of a package is already on its
/// registry.
///
/// A package's own `query` wins, then its `publishers` entry's, and an empty
/// one turns the check off. Otherwise [`Publisher::Cargo`] bound for crates.io
/// is read from the sparse index, [`Publisher::Npm`] queries the npm packument
/// directly, and [`Publisher::Command`] has no check.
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
        Publisher::Npm {
            packer,
            recipe,
            options: _,
        } => (packer.as_str(), recipe),
        Publisher::Command { name, recipe } => (name.as_str(), recipe),
    };
    let manifest = root.join(&spec.path);
    let declared = spec.query.as_ref().or_else(|| {
        config
            .publishers
            .get(name)
            .or_else(|| {
                (spec.publisher.is_none()
                    && spec.ecosystem.is_none()
                    && matches!(
                        publisher,
                        Publisher::Npm {
                            packer: _,
                            recipe: _,
                            options: _
                        }
                    ))
                .then(|| config.publishers.get("bun"))
                .flatten()
            })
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
        Publisher::Npm {
            packer: _,
            recipe,
            options: _,
        } => {
            let registry_url = resolve_npm_registry(recipe, spec, &manifest)?;
            Ok(Check::Npm {
                registry: registry_url,
                name: manifest_name(&manifest)?,
            })
        }
    }
}

/// Direct npm upload settings resolved for a stock [`Publisher::Npm`] upload.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NpmUpload {
    /// Package manager used solely to pack the `.tgz` archive (`bun`, `pnpm`,
    /// `npm`, or `yarn`).
    pub packer: NpmPacker,
    /// Target npm-compatible registry root URL.
    pub registry: String,
    /// Package visibility (`public` or `restricted`).
    pub access: NpmAccess,
    /// Authentication mode (`auto`, `token`, or `oidc`).
    pub auth: NpmAuth,
    /// Sigstore v0.3 provenance attestation policy (`auto`, `always`, `never`).
    pub provenance: NpmProvenance,
    /// npm dist-tag (`latest` for stable releases, prerelease identifier for
    /// candidates).
    pub dist_tag: String,
}

/// One upload `release` runs: a package, or one member of a workspace package.
#[derive(Debug, Clone, PartialEq, Eq, Builder)]
#[bok(no_to_builder)]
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
    /// Direct npm upload target when publishing via stock [`Publisher::Npm`].
    pub npm: Option<NpmUpload>,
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
    let publisher = Publisher::of(config, spec, root)?;
    let Some((recipe, options, members)) = publisher.workspace(config, spec, root)? else {
        let npm = match &publisher {
            Publisher::Npm {
                packer,
                recipe,
                options,
            } if spec.effective_publish_step(config).is_none() => {
                let registry_url = resolve_npm_registry(recipe, spec, &manifest)?;
                let access = resolve_npm_access(&manifest, &registry_url, options.access)?;
                let dist_tag =
                    prerelease_tag(&entry.version).unwrap_or_else(|| "latest".to_owned());
                Some(NpmUpload {
                    packer: *packer,
                    registry: registry_url,
                    access,
                    auth: options.auth,
                    provenance: options.provenance,
                    dist_tag,
                })
            }
            Publisher::ReleaseOnly
            | Publisher::Cargo {
                recipe: _,
                options: _,
            }
            | Publisher::Npm {
                packer: _,
                recipe: _,
                options: _,
            }
            | Publisher::Command { name: _, recipe: _ } => None,
        };
        let name = if npm.is_some() { manifest_name(&manifest)? } else { entry.name.clone() };
        return Ok(vec![Upload {
            name,
            version: entry.version.clone(),
            manifest,
            check: registry_check(config, spec, root, &entry.version)?,
            argv: entry.argv.clone(),
            workspace_deps: Vec::new(),
            npm,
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
            Upload::builder()
                .name(member.name)
                .version(member.version)
                .manifest(member.manifest)
                .argv(argv)
                .check(check)
                .workspace_deps(member.workspace_deps)
                .build()
        })
        .collect())
}

fn read_publish_config(manifest: &Path) -> Result<(Option<String>, Option<NpmAccess>)> {
    if manifest
        .file_name()
        .is_none_or(|name| name != "package.json")
    {
        return Ok((None, None));
    }
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let parsed: Value =
        serde_json::from_str(&raw).with_context(|| manifest.display().to_string())?;
    let publish_config = parsed.get("publishConfig");
    let registry = publish_config
        .and_then(|cfg| cfg.get("registry"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let access = publish_config
        .and_then(|cfg| cfg.get("access"))
        .and_then(Value::as_str)
        .and_then(|val| match val {
            "public" => Some(NpmAccess::Public),
            "restricted" => Some(NpmAccess::Restricted),
            _ => None,
        });
    Ok((registry, access))
}

fn resolve_npm_registry(
    recipe: &PublisherSpec,
    spec: &PackageSpec,
    manifest: &Path,
) -> Result<String> {
    if let Some(url) = resolve_registry(&recipe.registries, spec.registry.as_deref()) {
        return Ok(url);
    }
    let (manifest_registry, _) = read_publish_config(manifest)?;
    Ok(manifest_registry.unwrap_or_else(|| NPM_REGISTRY.to_owned()))
}

fn resolve_npm_access(
    manifest: &Path,
    registry_url: &str,
    explicit: Option<NpmAccess>,
) -> Result<NpmAccess> {
    if let Some(access) = explicit {
        return Ok(access);
    }
    let (_, manifest_access) = read_publish_config(manifest)?;
    if let Some(access) = manifest_access {
        return Ok(access);
    }
    let default = if registry_url.trim_end_matches('/') == NPM_REGISTRY {
        NpmAccess::Public
    } else {
        NpmAccess::Restricted
    };
    Ok(default)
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
        serde_json::from_str::<Value>(&raw)
            .with_context(|| manifest.display().to_string())?
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
    } else {
        raw.parse::<toml_edit::DocumentMut>()
            .with_context(|| manifest.display().to_string())?
            .get("package")
            .and_then(|package| package.get("name"))
            .and_then(Item::as_str)
            .map(str::to_owned)
    };
    name.with_context(|| format!("{} names no package", manifest.display()))
}

#[cfg(test)]
mod tests;
