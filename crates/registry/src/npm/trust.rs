//! npm trusted-publisher listing and creation API
//! (`GET` / `POST /-/package/<escaped-name>/trust`).
//!
//! Sends both `npm-auth-type: web` and `npm-command: trust` as documented in
//! `npm/api-documentation/api/registry.npmjs.com/trust.yaml`.

use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap};
use serde::{Deserialize, Serialize};

use super::client::npm_error_reason;
use super::web_auth::{WebAuthUrls, extract_otp_challenge, is_otp_challenge};
use super::{escaped_package_path, trimmed_registry};
use crate::{block, parse_retry_after, sensitive, unanswered, user_agent};

/// Permission granting direct package publishing via OIDC.
pub const GITHUB_TRUST_PUBLISH: &str = "createPackage";

/// Permission granting staged package publishing via OIDC.
pub const GITHUB_TRUST_STAGE: &str = "createStagedPackage";

/// Permission granting dist-tag updates via OIDC.
pub const GITHUB_TRUST_MANAGE_DIST_TAGS: &str = "manageDistTags";

/// Timeout for trust configuration requests.
const TRUST_TIMEOUT: Duration = Duration::from_secs(30);

/// Target GitHub repository and workflow filename to trust for npm publishing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubTrustedPublisher {
    /// Repository slug in `owner/repo` form.
    pub repository: String,
    /// Workflow file basename (such as `release.yml`).
    pub workflow: String,
    /// Optional GitHub Actions deployment environment restriction.
    pub environment: Option<String>,
}

/// Flattened trusted-publisher entry returned by npm's trust API.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrustEntry {
    /// Provider type (such as `"github"`).
    pub kind: String,
    /// Repository slug (`owner/repo`).
    pub repository: String,
    /// Workflow filename (such as `release.yml`).
    pub workflow: String,
    /// Optional GitHub Actions environment restriction.
    pub environment: Option<String>,
    /// Permissions granted to the workflow.
    pub permissions: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct TrustWire {
    #[serde(rename = "type")]
    kind: String,
    claims: TrustClaims,
    #[serde(default)]
    permissions: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct TrustClaims {
    repository: String,
    workflow_ref: WorkflowRef,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct WorkflowRef {
    file: String,
}

/// Structured result of an npm `/trust` call that may require browser 2FA OTP
/// or hit a `429` rate limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NpmTrustOutcome<T> {
    /// Request succeeded with its payload.
    Ready(T),
    /// Registry requested interactive web 2FA OTP (`401`).
    OtpRequired(WebAuthUrls),
    /// Registry returned `429 Too Many Requests` with an optional parsed
    /// `Retry-After` wait duration.
    RateLimited(Option<Duration>),
}

/// List trusted-publisher entries registered for `package_name` on `registry`,
/// returning [`NpmTrustOutcome::OtpRequired`] on `401` OTP challenges and
/// [`NpmTrustOutcome::RateLimited`] on `429`.
///
/// # Errors
///
/// Returns an error when the HTTP request fails or returns another non-2xx
/// status.
pub fn npm_list_trust_checked(
    registry: &str,
    package_name: &str,
    token: &str,
    otp: Option<&str>,
) -> Result<NpmTrustOutcome<Vec<TrustEntry>>> {
    let url = format!(
        "{}/-/package{}/trust",
        trimmed_registry(registry),
        escaped_package_path(package_name)
    );
    block(async {
        let http = reqwest::Client::builder()
            .user_agent(user_agent())
            .timeout(TRUST_TIMEOUT)
            .build()
            .context("HTTP client")?;
        let mut req = http
            .get(&url)
            .header(AUTHORIZATION, sensitive(&format!("Bearer {token}"))?)
            .header("npm-auth-type", "web")
            .header("npm-command", "trust");
        if let Some(otp) = otp.filter(|v| !v.is_empty()) {
            req = req.header("npm-otp", sensitive(otp)?);
        }
        let response = req.send().await.map_err(|error| unanswered(error, &url))?;
        let status = response.status();
        let headers = response.headers().clone();
        let retry_after = header_str(&headers, "retry-after");
        let body = response.text().await.unwrap_or_default();
        match status {
            StatusCode::NOT_FOUND => Ok(NpmTrustOutcome::Ready(Vec::new())),
            StatusCode::OK => {
                let items: Vec<TrustWire> = serde_json::from_str(&body)
                    .with_context(|| format!("parse npm trust list for {package_name}"))?;
                Ok(NpmTrustOutcome::Ready(
                    items
                        .into_iter()
                        .map(|item| TrustEntry {
                            kind: item.kind,
                            repository: item.claims.repository,
                            workflow: item.claims.workflow_ref.file,
                            environment: item.claims.environment,
                            permissions: item.permissions,
                        })
                        .collect(),
                ))
            }
            StatusCode::TOO_MANY_REQUESTS => Ok(NpmTrustOutcome::RateLimited(retry_delay(
                retry_after.as_deref(),
            ))),
            StatusCode::UNAUTHORIZED if is_otp_challenge(&headers, &body) => {
                let urls = extract_otp_challenge(&body, registry).with_context(|| {
                    format!(
                        "npm trust list for {package_name} requires 2FA OTP without challenge URL: {}",
                        npm_error_reason(&body)
                    )
                })?;
                Ok(NpmTrustOutcome::OtpRequired(urls))
            }
            _ => {
                let detail = npm_error_reason(&body);
                if detail.is_empty() {
                    bail!("npm trust list for {package_name} failed: {status}")
                }
                bail!("npm trust list for {package_name} failed: {status}: {detail}")
            }
        }
    })
}

/// List trusted-publisher entries registered for `package_name` on `registry`.
///
/// # Errors
///
/// Returns an error when the HTTP request fails, requires OTP, or returns a
/// non-200/404 status.
pub fn npm_list_trust(
    registry: &str,
    package_name: &str,
    token: &str,
    otp: Option<&str>,
) -> Result<Vec<TrustEntry>> {
    match npm_list_trust_checked(registry, package_name, token, otp)? {
        NpmTrustOutcome::Ready(entries) => Ok(entries),
        NpmTrustOutcome::OtpRequired(_) => {
            bail!("npm trust list for {package_name} failed: 401 OTP required")
        }
        NpmTrustOutcome::RateLimited(_) => {
            bail!("npm trust list for {package_name} failed: 429 Too Many Requests")
        }
    }
}

/// Register a GitHub Actions trusted-publisher entry for `package_name` on
/// `registry`, returning [`NpmTrustOutcome::OtpRequired`] on `401` OTP
/// challenges and [`NpmTrustOutcome::RateLimited`] on `429`.
///
/// # Errors
///
/// Returns an error when the registry rejects the creation request (including
/// `403` when a Granular Access Token with `bypass_2fa: true` is used).
pub fn npm_create_github_trust_checked(
    registry: &str,
    package_name: &str,
    token: &str,
    target: &GithubTrustedPublisher,
    otp: Option<&str>,
) -> Result<NpmTrustOutcome<()>> {
    let url = format!(
        "{}/-/package{}/trust",
        trimmed_registry(registry),
        escaped_package_path(package_name)
    );
    let payload = [TrustWire {
        kind: "github".to_owned(),
        claims: TrustClaims {
            repository: target.repository.clone(),
            workflow_ref: WorkflowRef {
                file: target.workflow.clone(),
            },
            environment: target.environment.clone(),
        },
        permissions: vec![GITHUB_TRUST_PUBLISH.to_owned()],
    }];
    let body_bytes = serde_json::to_vec(&payload).context("serialize npm trust payload")?;
    block(async {
        let http = reqwest::Client::builder()
            .user_agent(user_agent())
            .timeout(TRUST_TIMEOUT)
            .build()
            .context("HTTP client")?;
        let mut req = http
            .post(&url)
            .header(AUTHORIZATION, sensitive(&format!("Bearer {token}"))?)
            .header(CONTENT_TYPE, "application/json")
            .header("npm-auth-type", "web")
            .header("npm-command", "trust");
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
        let retry_after = header_str(&headers, "retry-after");
        let text = response.text().await.unwrap_or_default();
        if matches!(status, StatusCode::OK | StatusCode::CREATED) {
            return Ok(NpmTrustOutcome::Ready(()));
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Ok(NpmTrustOutcome::RateLimited(retry_delay(
                retry_after.as_deref(),
            )));
        }
        if status == StatusCode::UNAUTHORIZED && is_otp_challenge(&headers, &text) {
            let urls = extract_otp_challenge(&text, registry).with_context(|| {
                format!(
                    "npm trust create for {package_name} requires 2FA OTP without challenge URL: {}",
                    npm_error_reason(&text)
                )
            })?;
            return Ok(NpmTrustOutcome::OtpRequired(urls));
        }
        let detail = npm_error_reason(&text);
        if detail.is_empty() {
            bail!("npm trust create for {package_name} failed: {status}")
        }
        bail!("npm trust create for {package_name} failed: {status}: {detail}")
    })
}

/// Register a GitHub Actions trusted-publisher entry for `package_name` on
/// `registry`.
///
/// # Errors
///
/// Returns an error when the registry rejects the creation request (including
/// `403` when a Granular Access Token with `bypass_2fa: true` is used).
pub fn npm_create_github_trust(
    registry: &str,
    package_name: &str,
    token: &str,
    target: &GithubTrustedPublisher,
    otp: Option<&str>,
) -> Result<()> {
    match npm_create_github_trust_checked(registry, package_name, token, target, otp)? {
        NpmTrustOutcome::Ready(()) => Ok(()),
        NpmTrustOutcome::OtpRequired(_) => {
            bail!("npm trust create for {package_name} failed: 401 OTP required")
        }
        NpmTrustOutcome::RateLimited(_) => {
            bail!("npm trust create for {package_name} failed: 429 Too Many Requests")
        }
    }
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|val| val.to_str().ok())
        .map(str::to_owned)
}

fn retry_delay(raw: Option<&str>) -> Option<Duration> {
    let at = parse_retry_after(raw?)?;
    at.duration_since(SystemTime::now()).ok()
}
