//! GitHub Release asset upload helper with extension-based `Content-Type`.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use bytes::Bytes;
use ctl_core::forge::github::generated::client::ReposGetReleaseParams;
use ctl_core::forge::github::{GitHubClient, GitHubError};
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use serde_json::Value;
use verctl_core::repo::Repo;

use crate::{map_rest_error, parse_rate_limit_remaining, parse_retry_after};

/// Uploaded asset payload returned by GitHub's `uploads.github.com` endpoint.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct UploadedAsset {
    pub(crate) browser_download_url: String,
}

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
    gh: &GitHubClient,
    repo: &Repo,
    release_id: u64,
    upload_url: &str,
    name: &str,
    body: Bytes,
) -> Result<Result<UploadedAsset, GitHubError>> {
    let fetched;
    let template = if upload_url.is_empty() {
        let id = i64::try_from(release_id).context("release id out of range")?;
        let params = ReposGetReleaseParams {
            owner: repo.owner.clone(),
            repo: repo.name.clone(),
            release_id: id,
        };
        fetched = match gh.rest().repos_get_release(params).send().await {
            Ok(resp) => resp.into_value().upload_url.unwrap_or_default(),
            Err(error) => return Ok(Err(map_rest_error(gh, "repos_get_release", error).await)),
        };
        fetched.as_str()
    } else {
        upload_url
    };

    let base = template.replace("{?name,label}", "");
    let uri = format!("{base}?name={}", percent_encode_query(name));
    let response = match gh
        .http_client()
        .post(&uri)
        .header(CONTENT_TYPE, asset_content_type(name))
        .header(CONTENT_LENGTH, body.len())
        .body(body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(source) => {
            return Ok(Err(GitHubError::Transport {
                operation: "upload_release_asset",
                source: source.without_url(),
            }));
        }
    };

    let status = response.status();
    let rate_limit_remaining = parse_rate_limit_remaining(response.headers());
    let retry_after = parse_retry_after(response.headers());
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(source) => {
            return Ok(Err(GitHubError::Transport {
                operation: "upload_release_asset",
                source: source.without_url(),
            }));
        }
    };
    if !status.is_success() {
        let raw = String::from_utf8_lossy(&bytes);
        return Ok(Err(GitHubError::HttpStatus {
            operation: "upload_release_asset",
            status: status.as_u16(),
            rate_limit_remaining,
            retry_after,
            body: gh.token().redact(raw.trim()),
        }));
    }
    let asset =
        serde_json::from_slice::<UploadedAsset>(&bytes).map_err(|err| GitHubError::Decode {
            operation: "upload_release_asset",
            message: gh.token().redact(&err.to_string()),
        });
    Ok(asset)
}

/// GitHub's 422 for an upload or release whose name/tag already exists, from
/// [upload a release asset] and [create a release].
///
/// [upload a release asset]: https://docs.github.com/en/rest/releases/assets#upload-a-release-asset
/// [create a release]: https://docs.github.com/en/rest/releases/releases#create-a-release
pub(crate) fn is_already_exists(error: &GitHubError) -> bool {
    let GitHubError::HttpStatus {
        operation: _,
        status: 422,
        rate_limit_remaining: _,
        retry_after: _,
        body,
    } = error
    else {
        return false;
    };
    if let Ok(parsed) = serde_json::from_str::<Value>(body)
        && let Some(errors) = parsed.get("errors").and_then(Value::as_array)
    {
        return errors
            .iter()
            .any(|detail| detail.get("code").and_then(Value::as_str) == Some("already_exists"));
    }
    body.contains("already_exists")
}
