//! GitHub Release asset upload helper with extension-based `Content-Type`.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use http::{Method, Request, header};
use octocrab::models::repos::Asset;
use octocrab::{FromResponse, Octocrab};
use verctl_core::repo::Repo;

/// The HTTP `Content-Type` header for an uploaded GitHub Release asset name,
/// chosen from its filename suffix.
#[must_use]
pub fn asset_content_type(name: &str) -> &'static str {
    let path = Path::new(name);
    let Some(ext) = path.extension().and_then(OsStr::to_str) else {
        return "application/octet-stream";
    };
    if ext.eq_ignore_ascii_case("gz")
        && path
            .file_stem()
            .and_then(|stem| Path::new(stem).extension())
            .and_then(OsStr::to_str)
            .is_some_and(|inner| inner.eq_ignore_ascii_case("tar"))
    {
        return "application/gzip";
    }
    match ext.to_ascii_lowercase().as_str() {
        "tgz" => "application/gzip",
        "zip" => "application/zip",
        "dmg" => "application/x-apple-diskimage",
        "deb" => "application/vnd.debian.binary-package",
        "rpm" => "application/x-rpm",
        "msi" => "application/x-msi",
        "json" => "application/json",
        "sha256" | "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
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
/// `Content-Type` from [`asset_content_type`]. Uses `upload_url` directly when
/// present to avoid a redundant Release lookup, falling back to fetching the
/// Release only when `upload_url` is empty.
pub(crate) async fn post_release_asset(
    crab: &Octocrab,
    repo: &Repo,
    release_id: u64,
    upload_url: &str,
    name: &str,
    body: bytes::Bytes,
) -> Result<octocrab::Result<Asset>> {
    let fetched;
    let template = if upload_url.is_empty() {
        fetched = match crab
            .repos(&repo.owner, &repo.name)
            .releases()
            .get(release_id)
            .await
        {
            Ok(release) => release.upload_url,
            Err(error) => return Ok(Err(error)),
        };
        fetched.as_str()
    } else {
        upload_url
    };
    let base = template.replace("{?name,label}", "");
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

/// GitHub's 422 for an upload whose name the release already has, from
/// [upload a release asset].
///
/// [upload a release asset]: https://docs.github.com/en/rest/releases/assets#upload-a-release-asset
pub(crate) fn is_already_exists(error: &octocrab::Error) -> bool {
    matches!(error, octocrab::Error::GitHub { source, backtrace: _ }
    if source.status_code.as_u16() == 422
        && source.errors.iter().flatten().any(|detail| {
            detail.get("code").and_then(serde_json::Value::as_str) == Some("already_exists")
        }))
}
