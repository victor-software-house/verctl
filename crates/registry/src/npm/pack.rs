//! Package-manager-agnostic tarball packing (`bun`, `pnpm`, `npm`, `yarn`),
//! packed manifest validation, and npm publish JSON document builder.
//!
//! Follows `pnpm v12.27.0` (`build_publish_document`) and `libnpmpublish`:
//! validates package names before URL construction, rejects `private: true`,
//! `packageExtensions`, unscoped `restricted` access, and unresolved
//! `workspace:` / `catalog:` ranges, strips `patchedDependencies`, cleans
//! semver build metadata, and formats `dist.tarball` with `http://`.

use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::read::GzDecoder;
use semver::{BuildMetadata, Version};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha512};
use tar::Archive;
use tempfile::tempdir;
use verctl_core::process;
use verctl_core::publisher_spec::NpmPacker;

use super::sha1::sha1_hex;
use super::{escaped_package_name, trimmed_registry};

/// How long a package-manager pack command may run before timing out.
const PACK_TIMEOUT: Duration = Duration::from_mins(2);

/// Dependency sections inside a packed `package/package.json` whose ranges
/// must never leak unresolved workspace or catalog protocols.
const DEP_SECTIONS: [&str; 3] = ["dependencies", "optionalDependencies", "peerDependencies"];

/// Packed npm tarball and publish request document ready for
/// [`super::npm_publish`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PackedNpmPackage {
    /// Package name verified inside `package/package.json`.
    pub name: String,
    /// Cleaned package version verified inside `package/package.json`.
    pub version: String,
    /// SHA-512 Subresource Integrity digest (`sha512-<base64>`).
    pub integrity: String,
    /// SHA-1 hexadecimal digest (`dist.shasum`).
    pub shasum: String,
    /// Raw `.tgz` archive bytes (retained for provenance subject hashing).
    pub tarball_bytes: Vec<u8>,
    /// Complete npm registry `PUT` JSON publish document.
    pub document: Value,
}

impl PackedNpmPackage {
    /// Attach a raw (non-base64) Sigstore provenance bundle JSON string
    /// as `_attachments["<name>-<version>.sigstore"]`, matching `pnpm v12.27.0`
    /// and `libnpmpublish`.
    pub fn attach_provenance(&mut self, content_type: &str, bundle_json: &str) {
        let bundle_name = format!("{}-{}.sigstore", self.name, self.version);
        let len = bundle_json.len();
        if let Some(attachments) = self
            .document
            .get_mut("_attachments")
            .and_then(Value::as_object_mut)
        {
            attachments.insert(
                bundle_name,
                json!({
                    "content_type": content_type,
                    "data": bundle_json,
                    "length": len,
                }),
            );
        }
    }
}

/// Validate that `name` is a legal npm package name (scoped `@scope/pkg` or
/// unscoped `pkg`) containing no URL-injection characters, path traversal, or
/// whitespace.
///
/// Mirrors `libnpmpublish`'s `npa.resolve` / `pnpm`'s package-name gate so a
/// crafted `package.json` name cannot redirect authenticated `PUT` requests.
#[must_use]
pub fn is_valid_npm_package_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 214 || name.starts_with('.') || name.starts_with('_') {
        return false;
    }
    if name.contains('\\') || name.contains("..") || name.chars().any(char::is_whitespace) {
        return false;
    }
    let valid_segment = |seg: &str| {
        !seg.is_empty()
            && seg.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
            })
    };
    if let Some(rest) = name.strip_prefix('@') {
        let Some((scope, pkg)) = rest.split_once('/') else {
            return false;
        };
        !pkg.contains('/') && valid_segment(scope) && valid_segment(pkg)
    } else {
        !name.contains('/') && !name.contains('@') && valid_segment(name)
    }
}

/// Normalize an npm version string to `major.minor.patch` plus any prerelease,
/// stripping leading `=`/`v` prefixes and dropping `+build` metadata to match
/// the key npm registries index versions under.
///
/// # Errors
///
/// Returns an error when `raw` is not valid semantic versioning.
pub fn clean_npm_version(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_start_matches(['=', 'v']);
    let mut parsed =
        Version::parse(trimmed).with_context(|| format!("invalid npm semver version: {raw:?}"))?;
    parsed.build = BuildMetadata::EMPTY;
    Ok(parsed.to_string())
}

/// Run `packer` (`bun`, `pnpm`, `npm`, or `yarn`) to pack the package at
/// `manifest_path` into a `.tgz` archive, inspect the packed
/// `package/package.json`, verify manifest invariants, and build the npm
/// publish JSON document.
///
/// # Errors
///
/// Returns an error when the pack command fails, produces no `.tgz`, or
/// manifest validation fails.
#[bok::builder]
pub fn pack_publish_document_with(
    #[bok(default = NpmPacker::Bun)] packer: NpmPacker,
    manifest_path: &Path,
    expected_name: &str,
    expected_version: &str,
    access: &str,
    registry: &str,
    dist_tag: &str,
) -> Result<PackedNpmPackage> {
    let dir = manifest_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let staging = tempdir().context("create staging directory for npm pack")?;
    let safe_name = escaped_package_name(expected_name).replace("%2f", "-");
    let explicit_tarball = staging
        .path()
        .join(format!("{safe_name}-{expected_version}.tgz"));
    let argv = pack_argv(packer, dir, staging.path(), &explicit_tarball)?;
    // Suppress pack lifecycle scripts on bun, npm, pnpm, and Yarn Classic v1.
    // Yarn Berry v2+ has no flag or env var to skip prepack/postpack scripts
    // during `yarn pack`; `YARN_ENABLE_SCRIPTS=false` still blocks dependency
    // install scripts.
    let env = [
        ("npm_config_ignore_scripts", "true"),
        ("YARN_ENABLE_SCRIPTS", "false"),
    ];
    process::run_in(&argv, dir, &env, PACK_TIMEOUT).with_context(|| {
        format!(
            "{} pack failed for {expected_name}@{expected_version}",
            packer.as_str()
        )
    })?;
    let tarball = if explicit_tarball.is_file() {
        explicit_tarball
    } else {
        find_packed_tarball(staging.path(), packer)?
    };
    inspect_packed_tarball(
        &tarball,
        expected_name,
        expected_version,
        access,
        registry,
        dist_tag,
    )
}

/// Convenience wrapper around [`pack_publish_document_with`] using
/// [`NpmPacker::Bun`].
///
/// # Errors
///
/// Returns the same errors as [`pack_publish_document_with`].
pub fn pack_publish_document(
    manifest_path: &Path,
    expected_name: &str,
    expected_version: &str,
    access: &str,
    registry: &str,
    dist_tag: &str,
) -> Result<PackedNpmPackage> {
    pack_publish_document_with()
        .manifest_path(manifest_path)
        .expected_name(expected_name)
        .expected_version(expected_version)
        .access(access)
        .registry(registry)
        .dist_tag(dist_tag)
        .call()
}

pub(crate) fn pack_argv(
    packer: NpmPacker,
    package_dir: &Path,
    staging_dir: &Path,
    explicit_tarball: &Path,
) -> Result<Vec<String>> {
    let dir_str = staging_dir
        .to_str()
        .with_context(|| format!("non-UTF-8 staging dir: {}", staging_dir.display()))?;
    let tar_str = explicit_tarball
        .to_str()
        .with_context(|| format!("non-UTF-8 staging path: {}", explicit_tarball.display()))?;
    Ok(match packer {
        NpmPacker::Bun => vec![
            "bun".to_owned(),
            "pm".to_owned(),
            "pack".to_owned(),
            "--filename".to_owned(),
            tar_str.to_owned(),
            "--ignore-scripts".to_owned(),
            "--quiet".to_owned(),
        ],
        NpmPacker::Pnpm => vec![
            "pnpm".to_owned(),
            "pack".to_owned(),
            "--pack-destination".to_owned(),
            dir_str.to_owned(),
            "--config.ignore-scripts=true".to_owned(),
        ],
        NpmPacker::Npm => vec![
            "npm".to_owned(),
            "pack".to_owned(),
            "--pack-destination".to_owned(),
            dir_str.to_owned(),
            "--ignore-scripts".to_owned(),
            "--silent".to_owned(),
        ],
        NpmPacker::Yarn => {
            let classic = is_yarn_classic(package_dir);
            let output_flag = if classic { "--filename" } else { "--out" };
            let mut argv = vec![
                "yarn".to_owned(),
                "pack".to_owned(),
                output_flag.to_owned(),
                tar_str.to_owned(),
            ];
            if classic {
                argv.push("--ignore-scripts".to_owned());
            }
            argv
        }
    })
}

/// Detect Yarn Classic v1 (`# yarn lockfile v1`) vs Yarn Berry v2+
/// (`__metadata:` or `.yarnrc.yml`) walking up from `package_dir`.
fn is_yarn_classic(package_dir: &Path) -> bool {
    let mut cursor = Some(package_dir);
    while let Some(dir) = cursor {
        if dir.join(".yarnrc.yml").is_file() {
            return false;
        }
        let lock = dir.join("yarn.lock");
        if let Ok(head) = fs::read_to_string(&lock) {
            return head
                .lines()
                .take(5)
                .any(|line| line.contains("yarn lockfile v1"));
        }
        cursor = dir.parent();
    }
    false
}

pub(crate) fn find_packed_tarball(staging_dir: &Path, packer: NpmPacker) -> Result<PathBuf> {
    let mut tarballs = Vec::new();
    for entry in fs::read_dir(staging_dir)
        .with_context(|| format!("read staging dir {}", staging_dir.display()))?
    {
        let path = entry?.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("tgz") {
            tarballs.push(path);
        }
    }
    tarballs.sort();
    match tarballs.as_slice() {
        [only] => Ok(only.clone()),
        [] => bail!(
            "{} pack produced no .tgz archive in {}",
            packer.as_str(),
            staging_dir.display()
        ),
        many => bail!(
            "{} pack produced {} .tgz archives in {}; expected 1",
            packer.as_str(),
            many.len(),
            staging_dir.display()
        ),
    }
}

/// Inspect an already-packed `.tgz` tarball and construct the npm publish
/// document.
///
/// # Errors
///
/// Returns an error when the tarball cannot be read, contains no
/// `package/package.json`, or fails manifest validation.
pub fn inspect_packed_tarball(
    tarball_path: &Path,
    expected_name: &str,
    expected_version: &str,
    access: &str,
    registry: &str,
    dist_tag: &str,
) -> Result<PackedNpmPackage> {
    let contents = read_packed_contents(tarball_path)?;
    let mut manifest: Map<String, Value> = serde_json::from_str(&contents.manifest)
        .with_context(|| format!("parse package/package.json in {}", tarball_path.display()))?;
    let clean_ver = clean_npm_version(expected_version)?;
    validate_packed_manifest(&manifest, expected_name, &clean_ver, access)?;
    manifest.remove("patchedDependencies");

    let readme_for_root = match (
        manifest.get("readme").and_then(Value::as_str),
        contents.readme,
    ) {
        (Some(existing), _) => Some(existing.to_owned()),
        (None, Some((filename, body))) => {
            manifest.insert("readme".to_owned(), Value::String(body.clone()));
            manifest.insert("readmeFilename".to_owned(), Value::String(filename));
            Some(body)
        }
        (None, None) => None,
    };

    let tar_bytes = fs::read(tarball_path)
        .with_context(|| format!("read packed tarball {}", tarball_path.display()))?;
    let shasum = sha1_hex(&tar_bytes);
    let integrity = format!("sha512-{}", STANDARD.encode(Sha512::digest(&tar_bytes)));

    let attachment_name = format!("{expected_name}-{clean_ver}.tgz");
    let tarball_url = format!(
        "{}/{expected_name}/-/{attachment_name}",
        trimmed_registry(registry)
    )
    .replacen("https://", "http://", 1);
    let dist = json!({
        "integrity": integrity,
        "shasum": shasum,
        "tarball": tarball_url,
    });

    let description = manifest
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_owned);
    manifest.insert(
        "_id".to_owned(),
        Value::String(format!("{expected_name}@{clean_ver}")),
    );
    manifest.insert("version".to_owned(), Value::String(clean_ver.clone()));
    manifest.insert("dist".to_owned(), dist);

    let effective_tag = if dist_tag == "latest" {
        manifest
            .get("publishConfig")
            .and_then(Value::as_object)
            .and_then(|cfg| cfg.get("tag"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .unwrap_or(dist_tag)
    } else {
        dist_tag
    }
    .to_owned();

    let mut versions = Map::new();
    versions.insert(clean_ver.clone(), Value::Object(manifest));

    let mut dist_tags = Map::new();
    dist_tags.insert(effective_tag, Value::String(clean_ver.clone()));

    let mut attachments = Map::new();
    attachments.insert(
        attachment_name,
        json!({
            "content_type": "application/octet-stream",
            "data": STANDARD.encode(&tar_bytes),
            "length": tar_bytes.len(),
        }),
    );

    let mut root = Map::new();
    root.insert("_id".to_owned(), Value::String(expected_name.to_owned()));
    root.insert("name".to_owned(), Value::String(expected_name.to_owned()));
    if let Some(desc) = description {
        root.insert("description".to_owned(), Value::String(desc));
    }
    if let Some(readme) = readme_for_root {
        root.insert("readme".to_owned(), Value::String(readme));
    }
    root.insert("dist-tags".to_owned(), Value::Object(dist_tags));
    root.insert("versions".to_owned(), Value::Object(versions));
    root.insert("access".to_owned(), Value::String(access.to_owned()));
    root.insert("_attachments".to_owned(), Value::Object(attachments));

    Ok(PackedNpmPackage {
        name: expected_name.to_owned(),
        version: clean_ver,
        integrity,
        shasum,
        tarball_bytes: tar_bytes,
        document: Value::Object(root),
    })
}

/// Validate a packed `package/package.json` object against expected package
/// coordinates, publish rules, and dependency-range safety.
///
/// # Errors
///
/// Returns an error when the package is marked `private: true`, declares
/// `packageExtensions`, uses an invalid npm package name, restricts an
/// unscoped package, has name/version drift, or leaks any `workspace:` or
/// `catalog:` dependency range.
pub fn validate_packed_manifest(
    manifest: &Map<String, Value>,
    expected_name: &str,
    expected_version: &str,
    access: &str,
) -> Result<()> {
    if matches!(manifest.get("private"), Some(Value::Bool(true))) {
        bail!("package {expected_name:?} is marked private: true and cannot be published");
    }
    if manifest.contains_key("packageExtensions") {
        bail!(
            "package {expected_name:?} contains root-only packageExtensions, which must not be published"
        );
    }
    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .context(r#"packed package/package.json is missing a non-empty "name""#)?;
    ensure!(
        is_valid_npm_package_name(name),
        "invalid npm package name {name:?}"
    );
    ensure!(
        name.starts_with('@') || access != "restricted",
        "cannot set restricted access on unscoped package {name:?}"
    );
    let raw_version = manifest
        .get("version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .context(r#"packed package/package.json is missing a non-empty "version""#)?;
    let version = clean_npm_version(raw_version)?;
    ensure!(
        name == expected_name && version == expected_version,
        "packed package/package.json is {name}@{version}, expected {expected_name}@{expected_version}"
    );
    for section in DEP_SECTIONS {
        let Some(table) = manifest.get(section).and_then(Value::as_object) else {
            continue;
        };
        for (dep, range_val) in table {
            let Some(range) = range_val.as_str() else {
                continue;
            };
            if range.starts_with("workspace:") || range.starts_with("catalog:") {
                bail!(
                    "packed {name}@{version} leaked unresolved {section}.{dep} = {range:?}; refresh bun.lock before publishing"
                );
            }
        }
    }
    Ok(())
}

struct PackedContents {
    manifest: String,
    readme: Option<(String, String)>,
}

/// Match npm / pnpm / yarn / bun root readme glob (`{README,README.*}`,
/// case-insensitive).
fn is_readme_filename(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"readme"))
        && matches!(bytes.get(6), None | Some(b'.'))
}

fn read_packed_contents(tarball_path: &Path) -> Result<PackedContents> {
    let file = File::open(tarball_path)
        .with_context(|| format!("open packed tarball {}", tarball_path.display()))?;
    let decoder = GzDecoder::new(BufReader::new(file));
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .with_context(|| format!("read tar entries in {}", tarball_path.display()))?;
    let mut manifest = None;
    let mut readme = None;
    for entry in entries {
        let mut entry = entry
            .with_context(|| format!("read tar entry header in {}", tarball_path.display()))?;
        let path = entry
            .path()
            .with_context(|| format!("read tar entry path in {}", tarball_path.display()))?;
        let normalized = path.to_string_lossy().trim_start_matches("./").to_owned();
        if normalized == "package/package.json" {
            let mut text = String::new();
            entry.read_to_string(&mut text).with_context(|| {
                format!("read package/package.json in {}", tarball_path.display())
            })?;
            manifest = Some(text);
        } else if readme.is_none()
            && let Some(filename) = normalized.strip_prefix("package/")
            && !filename.contains('/')
            && is_readme_filename(filename)
        {
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_ok() {
                readme = Some((filename.to_owned(), text));
            }
        }
    }
    let manifest = manifest.with_context(|| {
        format!(
            "packed tarball {} contains no package/package.json",
            tarball_path.display()
        )
    })?;
    Ok(PackedContents { manifest, readme })
}
