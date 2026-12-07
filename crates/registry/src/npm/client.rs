//! Direct HTTP client for npm-compatible registries.
//!
//! Covers packument lookup, tarball `HEAD` probing, version-status queries,
//! and direct `PUT` package uploads.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;
use verctl_core::lookup;

use super::pack::PackedNpmPackage;
use super::web_auth::{WebAuthUrls, extract_otp_challenge, is_otp_challenge};
use super::{escaped_package_path, trimmed_registry};
use crate::protocol::RegistryError;
use crate::tls::http_client_for_url;
use crate::{block, parse_retry_after, sensitive, unanswered};

/// Timeout for packument, status, and tarball `HEAD` queries.
const QUERY_TIMEOUT: Duration = Duration::from_secs(30);

/// Timeout for package tarball uploads.
const UPLOAD_TIMEOUT: Duration = Duration::from_mins(5);

/// Authentication mode for direct npm `PUT` publish calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NpmPublishAuth {
    /// Non-interactive bearer token (CI OIDC exchange or static token).
    Token,
    /// Interactive browser web-auth session (`npm-auth-type: web`).
    InteractiveWeb,
}

/// Structured outcome of a direct npm `PUT /<escaped-name>` publish request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NpmPublishOutcome {
    /// Registry accepted the package version (any `2xx` status, including
    /// `200 OK`, `201 Created`, and `202 Accepted` for async/staged publishes).
    Published,
    /// Registry reported the package version already exists (`409 Conflict` or
    /// `403 Forbidden` with an already-published refusal).
    AlreadyPublished,
    /// Registry rate-limited the upload (`429 Too Many Requests`).
    RateLimited {
        /// Raw `Retry-After` header text when provided.
        retry_after: Option<String>,
        /// Parsed instant from `Retry-After`, when parseable.
        retry_at: Option<SystemTime>,
        /// Error detail returned by the registry, if any.
        detail: Option<String>,
    },
    /// Registry rejected the upload with `401` and an interactive one-time
    /// password (OTP) / web 2FA challenge (`authUrl`/`loginUrl` + `doneUrl`).
    OtpRequired(WebAuthUrls),
}

/// Lifecycle state reported by `GET
/// /-/package/{name}/version/{version}/status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NpmVersionLifecycle {
    /// Live and installable.
    Published,
    /// Still being validated by the registry.
    Validating,
    /// Waiting for maintainer approval in staging.
    Staged,
    /// Blocked by automated registry validation.
    Blocked,
    /// Published and later removed.
    Deleted,
}

#[derive(Deserialize)]
struct Packument {
    #[serde(default)]
    versions: BTreeMap<String, Value>,
}

enum PackumentEntry {
    Missing,
    Present(Option<String>),
}

/// Check whether `registry` lists `version` of `name` by querying its
/// install packument (`GET <registry>/<escaped-name>`).
///
/// # Errors
///
/// Returns [`lookup::Unavailable`] on network errors, timeouts, or 5xx/429
/// status codes, and a plain error on unexpected client errors or malformed
/// JSON.
pub fn npm_packument_lists(
    registry: &str,
    name: &str,
    version: &str,
    token: Option<&str>,
) -> Result<bool> {
    Ok(matches!(
        fetch_packument_tarball(registry, name, version, token)?,
        PackumentEntry::Present(_)
    ))
}

/// Confirm that `registry` both lists `version` in its packument and serves
/// the version's `dist.tarball` with a `2xx` status on `HEAD` (matching
/// `pnpm v12.27.0`'s `publish_wait/probe.rs`).
///
/// # Errors
///
/// Returns [`lookup::Unavailable`] on transient network or 5xx/429 failures,
/// or an error if `dist.tarball` is malformed or carries embedded credentials.
pub fn npm_version_ready(
    registry: &str,
    name: &str,
    version: &str,
    token: Option<&str>,
) -> Result<bool> {
    let tarball_url = match fetch_packument_tarball(registry, name, version, token)? {
        PackumentEntry::Missing => return Ok(false),
        PackumentEntry::Present(None) => return Ok(true),
        PackumentEntry::Present(Some(url)) => url,
    };
    validate_tarball_url(&tarball_url)?;
    block(async {
        let http = http_client_for_url(&tarball_url, QUERY_TIMEOUT)?;
        let mut req = http.head(&tarball_url).header(CACHE_CONTROL, "no-cache");
        if same_origin(&tarball_url, registry)
            && let Some(token) = token.filter(|t| !t.is_empty())
        {
            req = req.header(AUTHORIZATION, sensitive(&format!("Bearer {token}"))?);
        }
        let response = req
            .send()
            .await
            .map_err(|error| unanswered(error, &tarball_url))?;
        match response.status() {
            status if status.is_success() => Ok(true),
            StatusCode::NOT_FOUND => Ok(false),
            status
                if lookup::no_answer(
                    status.as_u16(),
                    response
                        .headers()
                        .get("x-ratelimit-remaining")
                        .map(HeaderValue::as_bytes),
                ) =>
            {
                Err(lookup::unavailable(anyhow!("HEAD {tarball_url}: {status}")))
            }
            status => bail!("HEAD {tarball_url}: {status}"),
        }
    })
}

async fn send_bearer_get(url: &str, token: &str) -> Result<reqwest::Response> {
    let http = http_client_for_url(url, QUERY_TIMEOUT)?;
    http.get(url)
        .header(AUTHORIZATION, sensitive(&format!("Bearer {token}"))?)
        .header(CACHE_CONTROL, "no-cache")
        .send()
        .await
        .map_err(|error| unanswered(error, url))
}

/// Query npm's official version lifecycle endpoint
/// `GET /-/package/{escaped-name}/version/{version}/status`.
///
/// # Errors
///
/// Returns an error on HTTP failure, non-200/404 status, or malformed JSON.
pub fn npm_version_status(
    registry: &str,
    name: &str,
    version: &str,
    token: &str,
) -> Result<Option<NpmVersionLifecycle>> {
    let url = format!(
        "{}/-/package{}/version/{version}/status",
        trimmed_registry(registry),
        escaped_package_path(name)
    );
    block(async {
        let response = send_bearer_get(&url, token).await?;
        match response.status() {
            StatusCode::OK => {
                #[derive(Deserialize)]
                struct Reply {
                    status: NpmVersionLifecycle,
                }
                let body = response
                    .text()
                    .await
                    .map_err(|error| unanswered(error, &url))?;
                let parsed: Reply = serde_json::from_str(&body)
                    .with_context(|| format!("parse npm version status from {url}"))?;
                Ok(Some(parsed.status))
            }
            StatusCode::NOT_FOUND => Ok(None),
            status => {
                let body = response.text().await.unwrap_or_default();
                let detail = npm_error_reason(&body);
                if detail.is_empty() {
                    bail!("GET {url}: {status}")
                }
                bail!("GET {url}: {status}: {detail}")
            }
        }
    })
}

/// Upload `packed` directly to `registry` via `PUT <registry>/<escaped-name>`
/// using a non-interactive bearer token (CI OIDC or static token).
///
/// # Errors
///
/// Returns an error when the HTTP request fails or the registry refuses the
/// upload with a non-recoverable status.
pub fn npm_publish(
    registry: &str,
    token: &str,
    packed: &PackedNpmPackage,
    otp: Option<&str>,
) -> Result<NpmPublishOutcome> {
    npm_publish_with_auth(registry, token, packed, otp, NpmPublishAuth::Token)
}

/// Upload `packed` directly to `registry` with explicit interactive vs token
/// auth headers.
pub(crate) fn npm_publish_with_auth(
    registry: &str,
    token: &str,
    packed: &PackedNpmPackage,
    otp: Option<&str>,
    auth: NpmPublishAuth,
) -> Result<NpmPublishOutcome> {
    let url = format!(
        "{}{}",
        trimmed_registry(registry),
        escaped_package_path(&packed.name)
    );
    let body_bytes =
        serde_json::to_vec(&packed.document).context("serialize npm publish document")?;
    block(async {
        let http = http_client_for_url(&url, UPLOAD_TIMEOUT)?;
        let mut req = http
            .put(&url)
            .header(AUTHORIZATION, sensitive(&format!("Bearer {token}"))?)
            .header(CONTENT_TYPE, "application/json")
            .header("npm-command", "publish");
        if auth == NpmPublishAuth::InteractiveWeb {
            req = req.header("npm-auth-type", "web");
        }
        if let Some(otp) = otp.filter(|v| !v.is_empty()) {
            req = req.header("npm-otp", sensitive(otp)?);
        }
        let response = req
            .body(body_bytes)
            .send()
            .await
            .map_err(|error| unanswered(error, &url))?;
        let status = response.status();
        let headers = response.headers().clone();
        let retry_after = headers
            .get("retry-after")
            .and_then(|val| val.to_str().ok())
            .map(str::to_owned);
        let text = response.text().await.unwrap_or_default();
        match status {
            status if status.is_success() => Ok(NpmPublishOutcome::Published),
            StatusCode::UNAUTHORIZED if is_otp_challenge(&headers, &text) => {
                if let Some(urls) = extract_otp_challenge(&text, registry) {
                    return Ok(NpmPublishOutcome::OtpRequired(urls));
                }
                Err(RegistryError::OtpChallengeMissingUrl {
                    operation: "npm publish".to_owned(),
                    package: format!("{}@{}", packed.name, packed.version),
                    detail: npm_error_reason(&text),
                }
                .into())
            }
            StatusCode::FORBIDDEN if text.contains("E_STAGE_REQUIRED") => {
                Err(RegistryError::StageRequired {
                    package: packed.name.clone(),
                    version: packed.version.clone(),
                    url: url.clone(),
                }
                .into())
            }
            StatusCode::FORBIDDEN if is_already_published_403(&text) => {
                Ok(NpmPublishOutcome::AlreadyPublished)
            }
            StatusCode::CONFLICT => Ok(NpmPublishOutcome::AlreadyPublished),
            StatusCode::TOO_MANY_REQUESTS => {
                let retry_at = retry_after.as_deref().and_then(parse_retry_after);
                let detail = npm_error_reason(&text);
                Ok(NpmPublishOutcome::RateLimited {
                    retry_after,
                    retry_at,
                    detail: (!detail.is_empty()).then_some(detail),
                })
            }
            _ => {
                let detail = npm_error_reason(&text);
                if detail.is_empty() {
                    bail!(
                        "npm publish {}@{} to {url} failed: {status}",
                        packed.name,
                        packed.version
                    )
                }
                bail!(
                    "npm publish {}@{} to {url} failed: {status}: {detail}",
                    packed.name,
                    packed.version
                )
            }
        }
    })
}

/// Query package visibility via `GET /-/package/{escaped-name}/visibility`.
///
/// Matches `pnpm v12.27.0` and `libnpmpublish`'s provenance pre-check.
/// Returns `Ok(Some(true))` for a public package and `Ok(Some(false))` for a
/// private package.
/// Returns `Ok(None)` when the package is absent (`404`) or the endpoint is
/// unsupported.
///
/// # Errors
///
/// Returns an error on network/TLS failures or unexpected non-2xx/404 status
/// codes.
pub fn npm_package_is_public(registry: &str, name: &str, token: &str) -> Result<Option<bool>> {
    let url = format!(
        "{}/-/package{}/visibility",
        trimmed_registry(registry),
        escaped_package_path(name)
    );
    block(async {
        let response = send_bearer_get(&url, token).await?;
        match response.status() {
            StatusCode::OK => {
                #[derive(Deserialize)]
                struct Visibility {
                    public: bool,
                }
                let body = response
                    .text()
                    .await
                    .map_err(|error| unanswered(error, &url))?;
                let parsed: Visibility = serde_json::from_str(&body)
                    .with_context(|| format!("parse package visibility from {url}"))?;
                Ok(Some(parsed.public))
            }
            StatusCode::NOT_FOUND
            | StatusCode::METHOD_NOT_ALLOWED
            | StatusCode::NOT_IMPLEMENTED => Ok(None),
            status => {
                let body = response.text().await.unwrap_or_default();
                let detail = npm_error_reason(&body);
                if detail.is_empty() {
                    bail!("GET {url}: {status}")
                }
                bail!("GET {url}: {status}: {detail}")
            }
        }
    })
}

/// Extract a concise human-readable error message from an npm registry JSON or
/// plain-text error body.
pub(crate) fn npm_error_reason(body: &str) -> String {
    #[derive(Deserialize)]
    struct NpmError {
        error: Option<String>,
        message: Option<String>,
    }
    serde_json::from_str::<NpmError>(body).map_or_else(
        |_| body.trim().to_owned(),
        |parsed| {
            parsed
                .error
                .or(parsed.message)
                .map_or_else(|| body.trim().to_owned(), |msg| msg.trim().to_owned())
        },
    )
}

fn fetch_packument_tarball(
    registry: &str,
    name: &str,
    version: &str,
    token: Option<&str>,
) -> Result<PackumentEntry> {
    let url = format!(
        "{}{}",
        trimmed_registry(registry),
        escaped_package_path(name)
    );
    block(async {
        let http = http_client_for_url(&url, QUERY_TIMEOUT)?;
        let mut req = http
            .get(&url)
            .header(
                ACCEPT,
                "application/vnd.npm.install-v1+json, application/json",
            )
            .header(CACHE_CONTROL, "no-cache");
        if let Some(token) = token.filter(|t| !t.is_empty()) {
            req = req.header(AUTHORIZATION, sensitive(&format!("Bearer {token}"))?);
        }
        let response = req.send().await.map_err(|error| unanswered(error, &url))?;
        match response.status() {
            StatusCode::OK => {
                let body = response
                    .text()
                    .await
                    .map_err(|error| unanswered(error, &url))?;
                let parsed: Packument = serde_json::from_str(&body)
                    .with_context(|| format!("parse npm packument from {url}"))?;
                let Some(manifest) = parsed.versions.get(version) else {
                    return Ok(PackumentEntry::Missing);
                };
                let tarball = manifest
                    .get("dist")
                    .and_then(|dist| dist.get("tarball"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Ok(PackumentEntry::Present(tarball))
            }
            StatusCode::NOT_FOUND => Ok(PackumentEntry::Missing),
            status
                if lookup::no_answer(
                    status.as_u16(),
                    response
                        .headers()
                        .get("x-ratelimit-remaining")
                        .map(HeaderValue::as_bytes),
                ) =>
            {
                Err(lookup::unavailable(anyhow!("GET {url}: {status}")))
            }
            status => {
                let body = response.text().await.unwrap_or_default();
                let detail = npm_error_reason(&body);
                if detail.is_empty() {
                    bail!("GET {url}: {status}")
                }
                bail!("GET {url}: {status}: {detail}")
            }
        }
    })
}

fn validate_tarball_url(raw: &str) -> Result<()> {
    let parsed = Url::parse(raw).with_context(|| format!("invalid dist.tarball URL: {raw:?}"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        bail!("dist.tarball must be an HTTP(S) URL without embedded credentials: {raw:?}");
    }
    Ok(())
}

fn same_origin(url: &str, registry: &str) -> bool {
    let (Ok(a), Ok(b)) = (Url::parse(url), Url::parse(registry)) else {
        return false;
    };
    a.origin() == b.origin()
}

fn is_already_published_403(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("cannot publish over the previously published")
        || lower.contains("cannot publish over an existing")
}
