//! npm OIDC trusted-publishing token exchange
//! (`POST /-/npm/v1/oidc/token/exchange/package/<escaped-name>`).

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;

use super::client::npm_error_reason;
use super::{escaped_package_path, trimmed_registry};
use crate::{block, sensitive, unanswered, user_agent};

/// Timeout for the OIDC exchange call.
const OIDC_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Compute the GitHub Actions OIDC audience expected by an npm-compatible
/// registry (`npm:<host>`).
///
/// # Errors
///
/// Returns an error when `registry` is not a valid URL with a host.
pub fn npm_oidc_audience(registry: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(registry)
        .with_context(|| format!("invalid npm registry URL: {registry:?}"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("npm registry URL {registry:?} has no host"))?;
    Ok(format!("npm:{host}"))
}

#[derive(Deserialize)]
struct ExchangeReply {
    token: String,
}

/// Exchange a GitHub Actions OIDC JWT (`id_token` issued for
/// [`npm_oidc_audience`]) for a short-lived npm publish token for
/// `package_name`.
///
/// Neither `id_token` nor the returned publish token is ever written into an
/// error message.
///
/// # Errors
///
/// Returns an error when the exchange endpoint rejects the request or returns
/// no `token` field.
pub fn npm_exchange_oidc_token(
    registry: &str,
    package_name: &str,
    id_token: &str,
) -> Result<String> {
    let url = format!(
        "{}/-/npm/v1/oidc/token/exchange/package{}",
        trimmed_registry(registry),
        escaped_package_path(package_name)
    );
    block(async {
        let http = reqwest::Client::builder()
            .user_agent(user_agent())
            .timeout(OIDC_EXCHANGE_TIMEOUT)
            .build()
            .context("HTTP client")?;
        let response = http
            .post(&url)
            .header(AUTHORIZATION, sensitive(&format!("Bearer {id_token}"))?)
            .send()
            .await
            .map_err(|error| unanswered(error, &url))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !matches!(status, StatusCode::OK | StatusCode::CREATED) {
            let detail = npm_error_reason(&body);
            if detail.is_empty() {
                bail!("npm OIDC token exchange for {package_name} failed: {status}")
            }
            bail!("npm OIDC token exchange for {package_name} failed: {status}: {detail}")
        }
        let parsed: ExchangeReply = serde_json::from_str(&body).with_context(|| {
            format!("parse npm OIDC token exchange response for {package_name}")
        })?;
        if parsed.token.is_empty() {
            bail!("npm OIDC token exchange for {package_name} returned an empty token");
        }
        Ok(parsed.token)
    })
}
