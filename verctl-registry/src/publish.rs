//! Direct crates.io package upload (`PUT <api>/crates/new`) built on Cargo's
//! transport-agnostic [`crates_io`] message format and `reqwest`.
//!
//! `verctl` runs `cargo package` once to produce the normalized `.crate`
//! tarball, streams `Cargo.toml` and any declared `README` out of the archive
//! via `flate2` (`zlib-rs`) + `tar`, constructs [`crates_io::NewCrate`], and
//! uploads through [`crates_io::Registry::publish`] over [`reqwest`]. That
//! keeps real HTTP status codes, real `Retry-After` headers, `cargo_compat`
//! `200 OK` error handling, and registry warnings without parsing `cargo
//! publish` stderr prose.

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use crates_io::{HttpClient, NewCrate, NewCrateDependency, Registry, Warnings};
use flate2::read::GzDecoder;
use http::{Request, Response, StatusCode};
use reqwest::header::HeaderValue;
use semver::VersionReq;
use tar::Archive;
use toml_edit::{DocumentMut, Item, TableLike, Value};
use verctl_core::http_date;

use crate::{block, user_agent};

/// How long one direct `.crate` upload HTTP request may run.
const UPLOAD_TIMEOUT: Duration = Duration::from_mins(5);

/// Normalized crate metadata extracted from a `.crate` tarball, ready to
/// upload via [`crates_io_publish`] or compare as JSON in parity tests.
pub struct PackageMetadata {
    inner: NewCrate,
}

impl fmt::Debug for PackageMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PackageMetadata")
            .field("name", &self.inner.name)
            .field("vers", &self.inner.vers)
            .field("deps", &self.inner.deps.len())
            .finish()
    }
}

impl PackageMetadata {
    /// Serialize the metadata into Cargo's `NewCrate` JSON object.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails.
    pub fn to_json(&self) -> Result<serde_json::Value> {
        serde_json::to_value(&self.inner).context("serialize NewCrate metadata")
    }
}

/// Warnings crates.io returned alongside a `200 OK` publish response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PublishWarnings {
    /// Category slugs crates.io ignored as invalid.
    pub invalid_categories: Vec<String>,
    /// Badge entries crates.io ignored as invalid.
    pub invalid_badges: Vec<String>,
    /// Other free-form warnings crates.io returned.
    pub other: Vec<String>,
}

impl PublishWarnings {
    /// Whether crates.io returned no warnings.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.invalid_categories.is_empty()
            && self.invalid_badges.is_empty()
            && self.other.is_empty()
    }

    /// Human-readable warning lines for surfacing to the operator.
    #[must_use]
    pub fn messages(&self, coord: &str) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.invalid_categories.is_empty() {
            lines.push(format!(
                "{coord}: crates.io ignored invalid categories: {}",
                self.invalid_categories.join(", ")
            ));
        }
        if !self.invalid_badges.is_empty() {
            lines.push(format!(
                "{coord}: crates.io ignored invalid badges: {}",
                self.invalid_badges.join(", ")
            ));
        }
        for note in &self.other {
            lines.push(format!("{coord}: crates.io warning: {note}"));
        }
        lines
    }
}

impl From<Warnings> for PublishWarnings {
    fn from(warnings: Warnings) -> Self {
        Self {
            invalid_categories: warnings.invalid_categories,
            invalid_badges: warnings.invalid_badges,
            other: warnings.other,
        }
    }
}

/// Structured outcome of a direct `PUT <api>/crates/new` upload.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PublishOutcome {
    /// The registry accepted the upload (`200 OK`).
    Published {
        /// Registry warnings returned alongside `200 OK`.
        warnings: PublishWarnings,
    },
    /// The registry reported that this exact crate version already exists.
    AlreadyPublished,
    /// The registry answered `429 Too Many Requests`.
    RateLimited {
        /// Raw `Retry-After` HTTP header value (or fallback timestamp text).
        retry_after: Option<String>,
        /// Parsed instant from `Retry-After` (IMF-fixdate or delta seconds).
        retry_at: Option<SystemTime>,
        /// Error detail returned by the registry, if any.
        detail: Option<String>,
    },
}

/// Read `<name>-<version>/Cargo.toml` (and any declared `readme` file) from a
/// `.crate` archive produced by `cargo package` into [`PackageMetadata`].
///
/// # Errors
///
/// Returns an error when the archive cannot be opened or read, when
/// `Cargo.toml` is missing or invalid TOML, when a declared `readme` file is
/// missing, or when a dependency version requirement fails to parse.
pub fn read_new_crate(tarball: &Path, name: &str, version: &str) -> Result<PackageMetadata> {
    let prefix = format!("{name}-{version}");
    let manifest_entry = format!("{prefix}/Cargo.toml");
    let raw_toml = read_archive_text(tarball, &manifest_entry)?
        .with_context(|| format!("{manifest_entry} missing from {}", tarball.display()))?;
    let document: DocumentMut = raw_toml
        .parse()
        .with_context(|| format!("parse {manifest_entry} from {}", tarball.display()))?;
    let package = document
        .get("package")
        .and_then(Item::as_table_like)
        .with_context(|| format!("[package] missing from {manifest_entry}"))?;

    let readme_file = match package.get("readme") {
        Some(Item::Value(Value::String(s))) => Some(s.value().clone()),
        _ => None,
    };
    let readme = match &readme_file {
        Some(file) => {
            let entry = format!("{prefix}/{}", file.trim_start_matches("./"));
            let content = read_archive_text(tarball, &entry)?.with_context(|| {
                format!("declared readme {entry} missing from {}", tarball.display())
            })?;
            Some(content)
        }
        None => None,
    };

    let deps = collect_dependencies(&document)?;
    let features = collect_features(&document);
    let badges = collect_badges(&document);

    Ok(PackageMetadata {
        inner: NewCrate {
            name: req_str(package, "name", &manifest_entry)?,
            vers: req_str(package, "version", &manifest_entry)?,
            deps,
            features,
            authors: opt_string_list(package, "authors"),
            description: opt_str(package, "description"),
            documentation: opt_str(package, "documentation"),
            homepage: opt_str(package, "homepage"),
            readme,
            readme_file,
            keywords: opt_string_list(package, "keywords"),
            categories: opt_string_list(package, "categories"),
            license: opt_str(package, "license"),
            license_file: opt_str(package, "license-file"),
            repository: opt_str(package, "repository"),
            badges,
            links: opt_str(package, "links"),
            rust_version: opt_str(package, "rust-version"),
        },
    })
}

/// Upload a packaged `.crate` file directly to `<base>/crates/new` via
/// [`crates_io::Registry::publish`] over [`reqwest`].
///
/// `base` is the API root (for example `https://crates.io/api/v1`,
/// `https://staging.crates.io/api/v1`, or a local mock URL).
///
/// # Errors
///
/// Returns an error when `tarball` cannot be opened, when the HTTP transport
/// fails, or when the registry answers with an unhandled non-2xx or
/// `cargo_compat` error.
pub fn crates_io_publish(
    base: &str,
    token: &str,
    metadata: &PackageMetadata,
    tarball: &Path,
) -> Result<PublishOutcome> {
    let file = File::open(tarball)
        .with_context(|| format!("open packaged crate {}", tarball.display()))?;
    let trimmed = base.trim_end_matches('/');
    let (host, api_path) = trimmed.strip_suffix("/api/v1").map_or_else(
        || (trimmed.to_owned(), ApiPath::RootOnly),
        |root| (root.to_owned(), ApiPath::Standard),
    );
    let transport = ReqwestTransport::new(api_path)?;
    let mut registry = Registry::new_handle(host, Some(token.to_owned()), transport, true);
    let url = format!("{trimmed}/crates/new");
    match registry.publish(&metadata.inner, &file) {
        Ok(warnings) => Ok(PublishOutcome::Published {
            warnings: PublishWarnings::from(warnings),
        }),
        Err(crates_io::Error::Api {
            code,
            headers,
            errors,
        }) => classify_api_error(&url, code, &headers, &errors),
        Err(crates_io::Error::Code {
            code,
            headers,
            body,
        }) if code == StatusCode::TOO_MANY_REQUESTS => {
            let (retry_after, retry_at) = retry_from_headers(&headers, &body);
            Ok(PublishOutcome::RateLimited {
                retry_after,
                retry_at,
                detail: (!body.trim().is_empty()).then(|| body.trim().to_owned()),
            })
        }
        Err(other) => Err(anyhow::Error::new(other).context(format!("PUT {url}"))),
    }
}

fn classify_api_error(
    url: &str,
    code: StatusCode,
    headers: &[String],
    errors: &[String],
) -> Result<PublishOutcome> {
    let joined = errors.join("; ");
    if code == StatusCode::TOO_MANY_REQUESTS {
        let (retry_after, retry_at) = retry_from_headers(headers, &joined);
        return Ok(PublishOutcome::RateLimited {
            retry_after,
            retry_at,
            detail: (!joined.is_empty()).then_some(joined),
        });
    }
    let lower = joined.to_ascii_lowercase();
    if lower.contains("already uploaded") || lower.contains("already exists") {
        return Ok(PublishOutcome::AlreadyPublished);
    }
    bail!("PUT {url} ({code}): {joined}")
}

/// Extract the retry instant from `Retry-After` HTTP headers first (RFC 9110
/// IMF-fixdate or integer delta seconds), falling back to a date prefix in
/// `detail` only when no `Retry-After` header was sent.
fn retry_from_headers(headers: &[String], detail: &str) -> (Option<String>, Option<SystemTime>) {
    for line in headers {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("retry-after")
        {
            let raw = value.trim();
            if raw.is_empty() {
                continue;
            }
            if let Ok(seconds) = raw.parse::<u64>() {
                let at = SystemTime::now().checked_add(Duration::from_secs(seconds));
                return (Some(raw.to_owned()), at);
            }
            if let Some(at) = http_date::parse(raw) {
                return (Some(raw.to_owned()), Some(at));
            }
            return (Some(raw.to_owned()), None);
        }
    }
    let lower = detail.to_ascii_lowercase();
    let marker = "try again after ";
    if let Some(at) = lower.find(marker)
        && let Some((instant, matched)) = http_date::parse_prefix(&detail[at + marker.len()..])
    {
        return (Some(matched.to_owned()), Some(instant));
    }
    (None, None)
}

/// Whether the target API base already includes `/api/v1` (production and
/// staging crates.io) or serves endpoints directly at its root (mock servers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApiPath {
    /// Keep the `/api/v1` prefix that `crates_io::Registry` inserts.
    Standard,
    /// Strip the `/api/v1` prefix for root-mounted mock servers.
    RootOnly,
}

/// [`crates_io::HttpClient`] backed by [`reqwest`] with rustls and sensitive
/// `Authorization` headers.
struct ReqwestTransport {
    client: reqwest::Client,
    api_path: ApiPath,
}

#[derive(Debug)]
struct TransportError(anyhow::Error);

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

impl StdError for TransportError {}

impl ReqwestTransport {
    fn new(api_path: ApiPath) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(user_agent())
            .timeout(UPLOAD_TIMEOUT)
            .build()
            .context("build crates.io upload HTTP client")?;
        Ok(Self { client, api_path })
    }
}

impl HttpClient for ReqwestTransport {
    type Error = TransportError;

    fn request(&self, req: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, Self::Error> {
        let (parts, body) = req.into_parts();
        let raw_url = parts.uri.to_string();
        let url = match self.api_path {
            ApiPath::Standard => raw_url,
            ApiPath::RootOnly => raw_url.replacen("/api/v1/", "/", 1),
        };
        let mut builder = self.client.request(parts.method, &url).body(body);
        for (name, value) in &parts.headers {
            let mut header_value = HeaderValue::from_bytes(value.as_bytes())
                .map_err(|err| TransportError(anyhow::Error::new(err)))?;
            if name.as_str().eq_ignore_ascii_case("authorization") {
                header_value.set_sensitive(true);
            }
            builder = builder.header(name, header_value);
        }
        block(async move {
            let response = builder
                .send()
                .await
                .with_context(|| format!("send request to {url}"))?;
            let status = response.status();
            let headers = response.headers().clone();
            let bytes = response
                .bytes()
                .await
                .with_context(|| format!("read response from {url}"))?;
            let mut out = Response::builder().status(status);
            for (name, value) in &headers {
                out = out.header(name, value);
            }
            out.body(bytes.to_vec())
                .context("build HTTP response for crates_io")
        })
        .map_err(TransportError)
    }
}

/// Stream a single UTF-8 file out of a gzip-compressed `.crate` tar archive,
/// stopping as soon as `want` is found without decompressing the rest.
fn read_archive_text(tarball: &Path, want: &str) -> Result<Option<String>> {
    let file = File::open(tarball).with_context(|| format!("open {}", tarball.display()))?;
    let decoder = GzDecoder::new(BufReader::new(file));
    let mut archive = Archive::new(decoder);
    for entry in archive
        .entries()
        .with_context(|| format!("read tar entries in {}", tarball.display()))?
    {
        let mut entry =
            entry.with_context(|| format!("read tar entry in {}", tarball.display()))?;
        let path = entry
            .path()
            .with_context(|| format!("read entry path in {}", tarball.display()))?;
        let normalized = path.to_string_lossy();
        let trimmed = normalized.trim_start_matches("./");
        if trimmed == want {
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .with_context(|| format!("read UTF-8 {want} from {}", tarball.display()))?;
            return Ok(Some(text));
        }
    }
    Ok(None)
}

fn req_str(table: &dyn TableLike, key: &str, context: &str) -> Result<String> {
    opt_str(table, key).with_context(|| format!("missing `{key}` in {context}"))
}

fn opt_str(table: &dyn TableLike, key: &str) -> Option<String> {
    table.get(key).and_then(Item::as_str).map(ToOwned::to_owned)
}

fn opt_string_list(table: &dyn TableLike, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(Item::as_array)
        .map_or_default(|array| {
            array
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
}

fn collect_features(document: &DocumentMut) -> BTreeMap<String, Vec<String>> {
    let Some(table) = document.get("features").and_then(Item::as_table_like) else {
        return BTreeMap::new();
    };
    table
        .iter()
        .map(|(name, item)| {
            let values = item.as_array().map_or_default(|array| {
                array
                    .iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            });
            (name.to_owned(), values)
        })
        .collect()
}

fn collect_badges(document: &DocumentMut) -> BTreeMap<String, BTreeMap<String, String>> {
    let Some(table) = document.get("badges").and_then(Item::as_table_like) else {
        return BTreeMap::new();
    };
    let mut badges = BTreeMap::new();
    for (name, item) in table.iter() {
        let Some(inner) = item.as_table_like() else {
            continue;
        };
        let mut attrs = BTreeMap::new();
        for (key, value) in inner.iter() {
            if let Some(rendered) = badge_value(value) {
                attrs.insert(key.to_owned(), rendered);
            }
        }
        badges.insert(name.to_owned(), attrs);
    }
    badges
}

fn badge_value(item: &Item) -> Option<String> {
    match item.as_value()? {
        Value::String(s) => Some(s.value().clone()),
        Value::Integer(n) => Some(n.value().to_string()),
        Value::Boolean(b) => Some(b.value().to_string()),
        Value::Float(_) | Value::Datetime(_) | Value::Array(_) | Value::InlineTable(_) => None,
    }
}

fn collect_dependencies(document: &DocumentMut) -> Result<Vec<NewCrateDependency>> {
    let mut deps = Vec::new();
    for (section, kind) in [
        ("dependencies", "normal"),
        ("dev-dependencies", "dev"),
        ("build-dependencies", "build"),
    ] {
        if let Some(table) = document.get(section).and_then(Item::as_table_like) {
            push_deps(table, kind, None, &mut deps)?;
        }
    }
    if let Some(targets) = document.get("target").and_then(Item::as_table_like) {
        for (cfg, item) in targets.iter() {
            let Some(target_table) = item.as_table_like() else {
                continue;
            };
            for (section, kind) in [
                ("dependencies", "normal"),
                ("dev-dependencies", "dev"),
                ("build-dependencies", "build"),
            ] {
                if let Some(table) = target_table.get(section).and_then(Item::as_table_like) {
                    push_deps(table, kind, Some(cfg), &mut deps)?;
                }
            }
        }
    }
    Ok(deps)
}

fn push_deps(
    table: &dyn TableLike,
    kind: &str,
    target: Option<&str>,
    out: &mut Vec<NewCrateDependency>,
) -> Result<()> {
    for (key, item) in table.iter() {
        if let Some(version) = item.as_str() {
            out.push(NewCrateDependency {
                optional: false,
                default_features: true,
                name: key.to_owned(),
                features: Vec::new(),
                version_req: normalize_req(version, key)?,
                target: target.map(ToOwned::to_owned),
                kind: kind.to_owned(),
                registry: None,
                explicit_name_in_toml: None,
                artifact: None,
                bindep_target: None,
                lib: false,
            });
            continue;
        }
        let Some(dep) = item.as_table_like() else {
            continue;
        };
        let Some(version) = opt_str(dep, "version") else {
            continue;
        };
        let (name, explicit_name_in_toml) = opt_str(dep, "package").map_or_else(
            || (key.to_owned(), None),
            |real| (real, Some(key.to_owned())),
        );
        let default_features = dep
            .get("default-features")
            .or_else(|| dep.get("default_features"))
            .and_then(Item::as_bool)
            .unwrap_or(true);
        let optional = dep.get("optional").and_then(Item::as_bool).unwrap_or(false);
        let features = opt_string_list(dep, "features");
        let registry = opt_str(dep, "registry");
        let artifact = dep.get("artifact").map(parse_artifact);
        let bindep_target = opt_str(dep, "target");
        let lib = dep.get("lib").and_then(Item::as_bool).unwrap_or(false);
        out.push(NewCrateDependency {
            optional,
            default_features,
            name,
            features,
            version_req: normalize_req(&version, key)?,
            target: target.map(ToOwned::to_owned),
            kind: kind.to_owned(),
            registry,
            explicit_name_in_toml,
            artifact,
            bindep_target,
            lib,
        });
    }
    Ok(())
}

fn parse_artifact(item: &Item) -> Vec<String> {
    if let Some(single) = item.as_str() {
        return vec![single.to_owned()];
    }
    item.as_array().map_or_default(|array| {
        array
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect()
    })
}

fn normalize_req(raw: &str, dep: &str) -> Result<String> {
    let parsed = VersionReq::parse(raw)
        .with_context(|| format!("parse version requirement {raw:?} for dependency {dep}"))?;
    Ok(parsed.to_string())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "unit test fixtures unwrap; a broken fixture fails the test"
)]
mod tests {
    use std::fs::File;
    use std::path::{Path, PathBuf};
    use std::time::UNIX_EPOCH;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use indoc::indoc;
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::task::spawn_blocking;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::{PublishOutcome, PublishWarnings, crates_io_publish, read_new_crate};

    fn make_crate_tarball(
        dir: &Path,
        name: &str,
        version: &str,
        files: &[(&str, &str)],
    ) -> PathBuf {
        let out = dir.join(format!("{name}-{version}.crate"));
        let file = File::create(&out).unwrap();
        let gz = GzEncoder::new(file, Compression::default());
        let mut builder = tar::Builder::new(gz);
        for (rel, body) in files {
            let mut header = tar::Header::new_gnu();
            let bytes = body.as_bytes();
            header.set_size(u64::try_from(bytes.len()).unwrap());
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("{name}-{version}/{rel}"), bytes)
                .unwrap();
        }
        let gz = builder.into_inner().unwrap();
        gz.finish().unwrap();
        out
    }

    #[test]
    fn read_new_crate_parses_metadata_readme_and_dependencies() {
        let dir = TempDir::new().unwrap();
        let manifest = indoc! {r#"
            [package]
            name = "demo"
            version = "0.2.0"
            edition = "2024"
            authors = ["Alice <alice@example.com>"]
            description = "Demo crate"
            license = "MIT"
            readme = "README.md"
            rust-version = "1.100.0"

            [badges.maintenance]
            status = "actively-developed"

            [features]
            default = ["extra"]
            extra = ["dep:serde"]

            [dependencies]
            anyhow = "1.0"
            serde = { version = "1.0.228", optional = true, default-features = false, features = ["derive"] }
            alias = { package = "real-dep", version = "=0.9.0" }

            [target.'cfg(unix)'.dependencies]
            libc = "0.2"
        "#};
        let tarball = make_crate_tarball(
            dir.path(),
            "demo",
            "0.2.0",
            &[("Cargo.toml", manifest), ("README.md", "# Demo\n")],
        );

        let metadata = read_new_crate(&tarball, "demo", "0.2.0").unwrap();
        let value = metadata.to_json().unwrap();
        assert_eq!(value["name"], "demo");
        assert_eq!(value["vers"], "0.2.0");
        assert_eq!(value["readme"], "# Demo\n");
        assert_eq!(value["readme_file"], "README.md");
        assert_eq!(value["rust_version"], "1.100.0");
        assert_eq!(
            value["badges"],
            json!({ "maintenance": { "status": "actively-developed" } })
        );
        let deps = value["deps"].as_array().unwrap();
        assert_eq!(deps.len(), 4);
        assert!(
            deps.iter()
                .any(|d| d["name"] == "anyhow" && d["version_req"] == "^1.0")
        );
        assert!(deps.iter().any(|d| {
            d["name"] == "real-dep"
                && d["explicit_name_in_toml"] == "alias"
                && d["version_req"] == "=0.9.0"
        }));
        assert!(deps.iter().any(|d| {
            d["name"] == "serde"
                && d["optional"] == true
                && d["default_features"] == false
                && d["features"] == json!(["derive"])
        }));
        assert!(deps.iter().any(|d| {
            d["name"] == "libc" && d["target"] == "cfg(unix)" && d["kind"] == "normal"
        }));
    }

    #[tokio::test]
    async fn crates_io_publish_handles_200_warnings_and_429_retry_after_header() {
        let dir = TempDir::new().unwrap();
        let manifest = indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
            edition = "2024"
        "#};
        let tarball = make_crate_tarball(dir.path(), "demo", "0.1.0", &[("Cargo.toml", manifest)]);
        let metadata = read_new_crate(&tarball, "demo", "0.1.0").unwrap();

        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/crates/new"))
            .and(header("authorization", "t0ken"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "warnings": {
                    "invalid_categories": ["bogus"],
                    "invalid_badges": [],
                    "other": ["notice"]
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let base = server.uri();
        let tb = tarball.clone();
        let ok = spawn_blocking(move || crates_io_publish(&base, "t0ken", &metadata, &tb))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            ok,
            PublishOutcome::Published {
                warnings: PublishWarnings {
                    invalid_categories: vec!["bogus".to_owned()],
                    invalid_badges: Vec::new(),
                    other: vec!["notice".to_owned()],
                }
            }
        );

        let metadata = read_new_crate(&tarball, "demo", "0.1.0").unwrap();
        Mock::given(method("PUT"))
            .and(path("/crates/new"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "Wed, 02 Dec 2026 15:49:31 GMT")
                    .set_body_json(json!({
                        "errors": [{ "detail": "Too many new crates." }]
                    })),
            )
            .mount(&server)
            .await;

        let base = server.uri();
        let limited =
            spawn_blocking(move || crates_io_publish(&base, "t0ken", &metadata, &tarball))
                .await
                .unwrap()
                .unwrap();
        let PublishOutcome::RateLimited {
            retry_after,
            retry_at,
            detail,
        } = limited
        else {
            panic!("expected RateLimited, got {limited:?}");
        };
        assert_eq!(
            retry_after.as_deref(),
            Some("Wed, 02 Dec 2026 15:49:31 GMT")
        );
        assert_eq!(
            retry_at
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            Some(1_796_226_571)
        );
        assert_eq!(detail.as_deref(), Some("Too many new crates."));
    }
}
