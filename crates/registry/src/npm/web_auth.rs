//! npm browser web-authentication (`POST /-/v1/login`, opaque `doneUrl`
//! polling) and 2FA OTP challenge recovery (`401` `authUrl`/`doneUrl`).
//!
//! Captures every wire quirk proven against live npm in `bun-release`:
//! - `POST /-/v1/login` sends `{"hostname": ...}` with `npm-auth-type: web` and
//!   `npm-command: login` (empty `{}` 401s on npmjs);
//! - `doneUrl` rewrites `registry.npmjs.org` to the configured registry origin
//!   (npm/cli#8875);
//! - `doneUrl` is polled as an opaque URL (path + query as returned), sleeping
//!   `max(interval, Retry-After)` on `202` and retrying `404` or empty `200`
//!   until `{ "token": "..." }` arrives.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use anyhow::{Context, Error, Result, bail};
use reqwest::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HeaderMap, RETRY_AFTER, WWW_AUTHENTICATE,
};
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::json;
use tokio::time;

use super::client::npm_error_reason;
use super::trimmed_registry;
use crate::tls::http_client_for_url;
use crate::{block, sensitive, unanswered};

/// Request timeout for web-auth initiation and individual poll calls.
const WEB_AUTH_TIMEOUT: Duration = Duration::from_secs(30);

/// Bounded timeout for best-effort session token revocation on exit.
const REVOKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Best-effort outcome of revoking an npm web-login token via
/// `DELETE /-/user/token/<token>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NpmTokenRevocation {
    /// Registry accepted revocation (`2xx`).
    Revoked,
    /// Token was already expired, invalid, or absent (`401` or `404`).
    AlreadyInvalid,
    /// Registry does not support token revocation (`405` or `501`).
    Unsupported,
    /// Revocation failed with an unexpected status or transport error.
    Failed {
        /// HTTP status code when the registry answered.
        status: Option<u16>,
        /// Redacted diagnostic message (never contains the token).
        reason: String,
    },
}

/// Browser authorization URL and opaque poll endpoint returned by npm web
/// login or 2FA OTP challenges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAuthUrls {
    /// Interactive browser authorization page for the operator.
    pub login: String,
    /// Opaque registry polling URL (already rewritten to target registry
    /// origin when needed).
    pub done: String,
}

#[derive(Deserialize)]
struct LoginReply {
    #[serde(rename = "loginUrl")]
    login: String,
    #[serde(rename = "doneUrl")]
    done: String,
}

#[derive(Deserialize)]
struct SessionToken {
    token: String,
}

#[derive(Deserialize)]
struct ChallengeBody {
    #[serde(rename = "authUrl")]
    auth: Option<String>,
    #[serde(rename = "loginUrl")]
    login: Option<String>,
    #[serde(rename = "doneUrl")]
    done: Option<String>,
}

/// Rewrite a `doneUrl` whose host is `registry.npmjs.org` to the origin of
/// `registry` when polling against a custom or mock registry (npm/cli#8875).
#[must_use]
pub fn rewrite_registry_done_url(done_url: &str, registry: &str) -> String {
    let (Ok(mut done), Ok(reg)) = (Url::parse(done_url), Url::parse(registry)) else {
        return done_url.to_owned();
    };
    if done.host_str() == Some("registry.npmjs.org")
        && let Some(reg_host) = reg.host_str()
    {
        let _ = done.set_scheme(reg.scheme());
        let _ = done.set_host(Some(reg_host));
        let _ = done.set_port(reg.port());
    }
    done.into()
}

/// Initiate npm browser login (`POST <registry>/-/v1/login`) sending
/// `{"hostname": host}` plus `npm-auth-type: web` and `npm-command: login`.
///
/// # Errors
///
/// Returns an error when the HTTP request fails, returns a non-2xx status, or
/// omits valid `loginUrl`/`doneUrl` fields.
pub fn request_login_urls(registry: &str, host: &str) -> Result<WebAuthUrls> {
    let url = format!("{}/-/v1/login", trimmed_registry(registry));
    let payload =
        serde_json::to_vec(&json!({ "hostname": host })).context("serialize login body")?;
    block(async {
        let http = http_client_for_url(&url, WEB_AUTH_TIMEOUT)?;
        let response = http
            .post(&url)
            .header(CONTENT_TYPE, "application/json")
            .header("npm-auth-type", "web")
            .header("npm-command", "login")
            .body(payload)
            .send()
            .await
            .map_err(|error| unanswered(error, &url))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            let detail = npm_error_reason(&body);
            if detail.is_empty() {
                bail!("npm web login at {url} failed: {status}")
            }
            bail!("npm web login at {url} failed: {status}: {detail}")
        }
        let parsed: LoginReply =
            serde_json::from_str(&body).context("parse npm web login response")?;
        validate_http_pair(&parsed.login, &parsed.done, registry)
            .context("npm web login returned invalid loginUrl or doneUrl")
    })
}

/// Poll an opaque npm `doneUrl` until `{ "token": "..." }` is returned or
/// `budget` elapses.
///
/// # Errors
///
/// Returns an error when `done_url` is invalid or `budget` expires before npm
/// issues a token.
pub fn poll_web_token(done_url: &str, interval: Duration, budget: Duration) -> Result<String> {
    let parsed = Url::parse(done_url).with_context(|| format!("invalid doneUrl: {done_url:?}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("doneUrl must be HTTP(S): {done_url:?}");
    }
    let started = Instant::now();
    block(async {
        let http = http_client_for_url(done_url, WEB_AUTH_TIMEOUT)?;
        loop {
            if started.elapsed() >= budget {
                bail!("npm web auth timed out after {}s", budget.as_secs());
            }
            let wait_first = interval.min(budget.saturating_sub(started.elapsed()));
            if !wait_first.is_zero() {
                time::sleep(wait_first).await;
            }
            let Ok(response) = http
                .get(done_url)
                .header(CACHE_CONTROL, "no-store")
                .send()
                .await
            else {
                continue;
            };
            let status = response.status();
            let retry_after_secs = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|val| val.to_str().ok())
                .and_then(|raw| raw.trim().parse::<u64>().ok())
                .unwrap_or(0);
            match status {
                StatusCode::OK => {
                    if let Ok(body) = response.text().await
                        && let Ok(parsed) = serde_json::from_str::<SessionToken>(&body)
                        && !parsed.token.is_empty()
                    {
                        return Ok(parsed.token);
                    }
                }
                StatusCode::ACCEPTED if retry_after_secs > 0 => {
                    let extra = Duration::from_secs(retry_after_secs).saturating_sub(interval);
                    let capped = extra.min(budget.saturating_sub(started.elapsed()));
                    if !capped.is_zero() {
                        time::sleep(capped).await;
                    }
                }
                _ => {}
            }
        }
    })
}

/// Whether `401` response headers or error text signal an npm 2FA OTP
/// challenge.
#[must_use]
pub fn is_otp_challenge(headers: &HeaderMap, body: &str) -> bool {
    let header_hit = headers
        .get(WWW_AUTHENTICATE)
        .and_then(|val| val.to_str().ok())
        .is_some_and(|val| val.to_ascii_lowercase().contains("otp"));
    header_hit || body.to_ascii_lowercase().contains("one-time pass")
}

/// Extract interactive web-auth OTP challenge URLs (`authUrl`/`doneUrl` or
/// `loginUrl`/`doneUrl`) from a `401` JSON response body.
#[must_use]
pub fn extract_otp_challenge(body: &str, registry: &str) -> Option<WebAuthUrls> {
    let parsed: ChallengeBody = serde_json::from_str(body).ok()?;
    let login = parsed.auth.or(parsed.login)?;
    let done = parsed.done?;
    validate_http_pair(&login, &done, registry)
}

fn validate_http_pair(login: &str, done: &str, registry: &str) -> Option<WebAuthUrls> {
    let parsed_login = Url::parse(login).ok()?;
    let parsed_done = Url::parse(done).ok()?;
    if !matches!(parsed_login.scheme(), "http" | "https")
        || !matches!(parsed_done.scheme(), "http" | "https")
    {
        return None;
    }
    Some(WebAuthUrls {
        login: login.to_owned(),
        done: rewrite_registry_done_url(done, registry),
    })
}

/// Best-effort revocation of an npm web-login session token via
/// `DELETE <registry>/-/user/token/<encoded-token>` (matching `npm logout`).
///
/// Never fails or leaks `token` into its diagnostic output so callers can
/// invoke it on session teardown and at most emit a warning on
/// [`NpmTokenRevocation::Failed`].
#[must_use]
pub fn revoke_web_token(registry: &str, token: &str) -> NpmTokenRevocation {
    if token.is_empty() {
        return NpmTokenRevocation::AlreadyInvalid;
    }
    let encoded = encode_path_segment(token);
    let url = format!("{}/-/user/token/{encoded}", trimmed_registry(registry));
    let redacted_url = format!("{}/-/user/token/<redacted>", trimmed_registry(registry));
    let auth_header = match sensitive(&format!("Bearer {token}")) {
        Ok(val) => val,
        Err(error) => {
            return NpmTokenRevocation::Failed {
                status: None,
                reason: format!("invalid bearer header for {redacted_url}: {error:#}"),
            };
        }
    };
    let result = block(async {
        let http = http_client_for_url(&url, REVOKE_TIMEOUT)?;
        let response = http
            .delete(&url)
            .header(AUTHORIZATION, auth_header)
            .header("npm-command", "logout")
            .send()
            .await
            .map_err(|error| Error::new(error.without_url()))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        Ok(match status {
            status if status.is_success() => NpmTokenRevocation::Revoked,
            StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => NpmTokenRevocation::AlreadyInvalid,
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
                NpmTokenRevocation::Unsupported
            }
            _ => {
                let detail = npm_error_reason(&body);
                let reason = if detail.is_empty() {
                    format!("DELETE {redacted_url} returned {status}")
                } else {
                    format!("DELETE {redacted_url} returned {status}: {detail}")
                };
                NpmTokenRevocation::Failed {
                    status: Some(status.as_u16()),
                    reason: scrub_token(&reason, token, &encoded),
                }
            }
        })
    });
    match result {
        Ok(outcome) => outcome,
        Err(error) => NpmTokenRevocation::Failed {
            status: None,
            reason: scrub_token(
                &format!("DELETE {redacted_url} failed: {error:#}"),
                token,
                &encoded,
            ),
        },
    }
}

fn encode_path_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn scrub_token(text: &str, token: &str, encoded: &str) -> String {
    let scrubbed = text.replace(token, "<redacted>");
    if encoded == token {
        scrubbed
    } else {
        scrubbed.replace(encoded, "<redacted>")
    }
}
