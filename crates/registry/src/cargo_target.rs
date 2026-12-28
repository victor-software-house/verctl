use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use toml_edit::{DocumentMut, Item};

/// The registry name Cargo gives crates.io, in `publish`, `--registry`, and
/// `registry.default`.
const CRATES_IO: &str = "crates-io";

/// Where a cargo package publishes, as far as verctl can tell.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CargoTarget {
    /// Every place Cargo reads the target names crates.io.
    CratesIo,
    /// Some place names another registry, or forbids publishing.
    Other,
    /// A file Cargo would read cannot be parsed, uses `include`, or defers to
    /// the workspace, so the target cannot be known without Cargo.
    Unknown,
}

/// The environment Cargo resolves `registry.default` from, passed in so a test
/// can plant it: `std::env::set_var` is `unsafe`, which this crate denies.
#[derive(Debug, Clone, Default)]
pub struct CargoEnv {
    /// `CARGO_REGISTRY_DEFAULT`.
    pub registry_default: Option<String>,
    /// `CARGO_HOME`, or `~/.cargo` when unset.
    pub cargo_home: Option<PathBuf>,
}

impl CargoEnv {
    /// Read `CARGO_REGISTRY_DEFAULT`, `CARGO_HOME`, and `HOME` from the
    /// process. An empty value counts as unset.
    #[must_use]
    pub fn from_env() -> Self {
        let non_empty = |key: &str| env::var_os(key).filter(|value| !value.is_empty());
        Self {
            registry_default: non_empty("CARGO_REGISTRY_DEFAULT")
                .map(|value| value.to_string_lossy().into_owned()),
            cargo_home: non_empty("CARGO_HOME")
                .map(PathBuf::from)
                .or_else(|| non_empty("HOME").map(|home| PathBuf::from(home).join(".cargo"))),
        }
    }
}

/// Where the stock cargo publisher would publish the package in `manifest`.
///
/// It is crates.io only when all of these apply:
///
/// - the package's `registry` in `.config/ver.toml` is unset, empty, or
///   `crates-io`;
/// - the manifest's `publish` is absent, `true`, or names only `crates-io`;
/// - the `registry.default` Cargo resolves for `cwd` is unset or `crates-io`.
///
/// The stock publisher runs from the repository root with `--manifest-path`,
/// so `cwd` is that root instead of the package directory.
///
/// `registry.default` resolves in Cargo's documented order. The first source
/// that sets it wins:
///
/// 1. `CARGO_REGISTRY_DEFAULT`;
/// 2. `.cargo/config.toml` in `cwd` and each parent up to the filesystem root;
/// 3. the config in `CARGO_HOME`.
///
/// A directory with both `config` and `config.toml` is read from
/// the extensionless file, as Cargo does ([hierarchical structure]).
///
/// # Errors
///
/// Returns an error when the manifest cannot be read.
///
/// [hierarchical structure]: https://doc.rust-lang.org/cargo/reference/config.html#hierarchical-structure
pub fn cargo_target(
    package_registry: Option<&str>,
    manifest: &Path,
    cwd: &Path,
    env: &CargoEnv,
) -> Result<CargoTarget> {
    if package_registry.is_some_and(|registry| !registry.is_empty() && registry != CRATES_IO) {
        return Ok(CargoTarget::Other);
    }
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    Ok(raw
        .parse::<DocumentMut>()
        .map_or(CargoTarget::Unknown, |document| {
            with_default(manifest_publish(&document), cwd, env)
        }))
}

/// Where the stock cargo publisher would publish a workspace member, from the
/// `publish` list `cargo metadata` resolves for it: `None` when the member
/// names no registry, which allows any.
///
/// It follows [`cargo_target`]. The result is crates.io only when all of
/// these apply:
///
/// - the package's `registry` is unset, empty, or `crates-io`;
/// - the list is absent or names only `crates-io`;
/// - the `registry.default` Cargo resolves for `cwd` is unset or `crates-io`.
#[must_use]
pub fn cargo_member_target(
    package_registry: Option<&str>,
    publish: Option<&[String]>,
    cwd: &Path,
    env: &CargoEnv,
) -> CargoTarget {
    if package_registry.is_some_and(|registry| !registry.is_empty() && registry != CRATES_IO) {
        return CargoTarget::Other;
    }
    let listed = match publish {
        None => CargoTarget::CratesIo,
        Some([only]) if only == CRATES_IO => CargoTarget::CratesIo,
        Some(_) => CargoTarget::Other,
    };
    with_default(listed, cwd, env)
}

/// `manifest`, the target the manifest's own `publish` allows, narrowed by the
/// `registry.default` Cargo resolves for `cwd`.
fn with_default(manifest: CargoTarget, cwd: &Path, env: &CargoEnv) -> CargoTarget {
    match manifest {
        CargoTarget::CratesIo => {}
        other @ (CargoTarget::Other | CargoTarget::Unknown) => return other,
    }
    match registry_default(cwd, env) {
        DefaultRegistry::Unset => CargoTarget::CratesIo,
        DefaultRegistry::Named(name) if name == CRATES_IO => CargoTarget::CratesIo,
        DefaultRegistry::Named(_) => CargoTarget::Other,
        DefaultRegistry::Unknown => CargoTarget::Unknown,
    }
}

/// What the manifest's `package.publish` specifies.
fn manifest_publish(document: &DocumentMut) -> CargoTarget {
    document
        .get("package")
        .and_then(|package| package.get("publish"))
        .map_or(CargoTarget::CratesIo, |publish| {
            match (publish.as_bool(), publish.as_array()) {
                (Some(true), _) => CargoTarget::CratesIo,
                (Some(false), _) => CargoTarget::Other,
                (None, Some(registries)) => {
                    let names: Vec<Option<&str>> =
                        registries.iter().map(|name| name.as_str()).collect();
                    if names == [Some(CRATES_IO)] {
                        CargoTarget::CratesIo
                    } else {
                        CargoTarget::Other
                    }
                }
                (None, None) => CargoTarget::Unknown,
            }
        })
}

/// The `registry.default` Cargo resolves.
#[derive(Debug, PartialEq, Eq)]
enum DefaultRegistry {
    Unset,
    Named(String),
    Unknown,
}

fn registry_default(cwd: &Path, env: &CargoEnv) -> DefaultRegistry {
    if let Some(name) = &env.registry_default {
        return DefaultRegistry::Named(name.clone());
    }
    let dirs = cwd.ancestors().map(|dir| dir.join(".cargo"));
    for dir in dirs.chain(env.cargo_home.iter().cloned()) {
        match config_default(&dir) {
            DefaultRegistry::Unset => {}
            found @ (DefaultRegistry::Named(_) | DefaultRegistry::Unknown) => return found,
        }
    }
    DefaultRegistry::Unset
}

/// `registry.default` from the config file in one Cargo config directory.
fn config_default(dir: &Path) -> DefaultRegistry {
    let Some(path) = ["config", "config.toml"]
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
    else {
        return DefaultRegistry::Unset;
    };
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| raw.parse::<DocumentMut>().ok())
        .filter(|document| !document.contains_key("include"))
        .map_or(DefaultRegistry::Unknown, |document| {
            match document
                .get("registry")
                .and_then(|registry| registry.get("default"))
            {
                None => DefaultRegistry::Unset,
                Some(Item::Value(value)) => {
                    value.as_str().map_or(DefaultRegistry::Unknown, |name| {
                        DefaultRegistry::Named(name.to_owned())
                    })
                }
                Some(_) => DefaultRegistry::Unknown,
            }
        })
}
