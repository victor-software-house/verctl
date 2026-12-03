//! GitHub Release asset upload helper with extension-based `Content-Type`.

use std::fmt::Write as _;

use anyhow::{Context, Result};
use http::{Method, Request, header};
use octocrab::models::repos::Asset;
use octocrab::{FromResponse, Octocrab};
use verctl_core::repo::Repo;

/// The HTTP `Content-Type` header for an uploaded GitHub Release asset name,
/// chosen from its filename suffix.
#[must_use]
pub fn asset_content_type(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        "application/gzip"
    } else if lower.ends_with(".zip") {
        "application/zip"
    } else if lower.ends_with(".dmg") {
        "application/x-apple-diskimage"
    } else if lower.ends_with(".deb") {
        "application/vnd.debian.binary-package"
    } else if lower.ends_with(".rpm") {
        "application/x-rpm"
    } else if lower.ends_with(".msi") {
        "application/x-msi"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".sha256") || lower.ends_with(".txt") {
        "text/plain; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

/// Percent-encodes a query parameter value per RFC 3986 unreserved bytes.
fn percent_encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Uploads `body` as release asset `name` on `release_id`, setting
/// `Content-Type` from [`asset_content_type`].
pub(crate) async fn post_release_asset(
    crab: &Octocrab,
    repo: &Repo,
    release_id: u64,
    name: &str,
    body: bytes::Bytes,
) -> Result<octocrab::Result<Asset>> {
    let release = match crab
        .repos(&repo.owner, &repo.name)
        .releases()
        .get(release_id)
        .await
    {
        Ok(release) => release,
        Err(error) => return Ok(Err(error)),
    };
    let base = release.upload_url.replace("{?name,label}", "");
    let uri = format!("{base}?name={}", percent_encode_query(name));
    let request = Request::builder()
        .method(Method::POST)
        .uri(&uri)
        .header(header::CONTENT_TYPE, asset_content_type(name))
        .header(header::CONTENT_LENGTH, body.len())
        .body(body)
        .with_context(|| format!("build asset upload request for {name}"))?;
    let response = match crab.execute(request).await {
        Ok(response) => response,
        Err(error) => return Ok(Err(error)),
    };
    let response = match octocrab::map_github_error(response).await {
        Ok(response) => response,
        Err(error) => return Ok(Err(error)),
    };
    Ok(Asset::from_response(response).await)
}
