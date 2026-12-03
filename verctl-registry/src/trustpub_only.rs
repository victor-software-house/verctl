//! crates.io `trustpub_only` settings and trusted-publisher entry cleanup.
//!
//! `GET <api>/crates/{name}` is public and exposes `crate.trustpub_only`.
//! `PATCH <api>/crates/{name}` updates `crate.trustpub_only` with an owner's
//! `trusted-publishing` token (see `rust-lang/crates.io`
//! `src/controllers/krate/update.rs`).

use std::collections::HashSet;

use anyhow::{Context, Result, bail, ensure};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use verctl_core::repo::Repo;

use crate::{
    GithubConfigsMeta, MAX_TRUSTED_PUBLISHER_PAGES, QueryReply, answer, block, client, reason,
    refusal, sensitive, unanswered,
};

#[cfg(test)]
mod tests;

/// Whether a crate on crates.io allows API-token publishing or restricts
/// publishing to Trusted Publishing (`trustpub_only`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishAccess {
    /// Enforce `trustpub_only = true` (reject API-token publishes).
    TrustedOnly,
    /// Set `trustpub_only = false` (allow API-token publishes).
    AllowTokens,
}

impl PublishAccess {
    const fn as_trustpub_only(self) -> bool {
        match self {
            Self::TrustedOnly => true,
            Self::AllowTokens => false,
        }
    }
}

/// What crates.io answered to `PATCH /api/v1/crates/{name}` for
/// `trustpub_only`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustpubOnlyOutcome {
    /// The crate setting now matches the requested [`PublishAccess`].
    Updated,
    /// crates.io refused the update (`400`, `401`, or `403`), with its detail.
    Refused {
        /// The error message crates.io returned.
        detail: String,
    },
}

/// Read `crate.trustpub_only` from `GET <base>/crates/{name}`.
///
/// Returns `Ok(None)` when crates.io answers `404 Not Found`. Needs no token.
///
/// # Errors
///
/// Returns an error when `name` is invalid, when crates.io cannot be reached,
/// or when the response cannot be parsed.
pub fn crates_io_trustpub_only(base: &str, name: &str) -> Result<Option<PublishAccess>> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!("{}/crates/{name}", base.trim_end_matches('/'));
    let body = match block(answer(&url, None))? {
        QueryReply::Body(body) => body,
        QueryReply::NotFound => return Ok(None),
        QueryReply::BadRequest(body) => {
            bail!("GET {url}: {}: {}", StatusCode::BAD_REQUEST, refusal(&body))
        }
    };
    let parsed: CrateResponse =
        serde_json::from_str(&body).with_context(|| format!("crates.io metadata of {name}"))?;
    let access = if parsed.krate.trustpub_only {
        PublishAccess::TrustedOnly
    } else {
        PublishAccess::AllowTokens
    };
    Ok(Some(access))
}

/// Update `crate.trustpub_only` via `PATCH <base>/crates/{name}` using `token`
/// (an owner's token carrying the `trusted-publishing` scope).
///
/// # Errors
///
/// Returns an error when `name` is invalid, when crates.io cannot be reached,
/// when the response status is unexpected, or when the returned `trustpub_only`
/// value does not match `access`.
pub fn crates_io_set_trustpub_only(
    base: &str,
    name: &str,
    token: &str,
    access: PublishAccess,
) -> Result<TrustpubOnlyOutcome> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!("{}/crates/{name}", base.trim_end_matches('/'));
    let payload = serde_json::to_string(&PatchCrateRequest {
        krate: PatchCrateBody {
            trustpub_only: access.as_trustpub_only(),
        },
    })
    .context("encode crates.io trustpub_only request")?;
    block(patch_crate(&url, name, token, payload, access))
}

async fn patch_crate(
    url: &str,
    name: &str,
    token: &str,
    payload: String,
    access: PublishAccess,
) -> Result<TrustpubOnlyOutcome> {
    let desired = access.as_trustpub_only();
    let response = client()?
        .patch(url)
        .header(AUTHORIZATION, sensitive(token)?)
        .header(CONTENT_TYPE, "application/json")
        .body(payload)
        .send()
        .await
        .map_err(|error| unanswered(error, url))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| unanswered(error, url))?;
    if status.is_success() {
        let parsed: CrateResponse = serde_json::from_str(&text)
            .with_context(|| format!("crates.io PATCH response of {name}"))?;
        ensure!(
            parsed.krate.trustpub_only == desired,
            "PATCH {url}: crates.io returned trustpub_only = {}, expected {desired}",
            parsed.krate.trustpub_only
        );
        return Ok(TrustpubOnlyOutcome::Updated);
    }
    if matches!(
        status,
        StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        return Ok(TrustpubOnlyOutcome::Refused {
            detail: refusal(&text),
        });
    }
    bail!("PATCH {url}: {status}: {}", reason(&text))
}

/// Delete every GitHub trusted publisher entry of `name` matching `repository`
/// and `workflow`, returning how many entries were deleted.
///
/// # Errors
///
/// Returns an error when listing or deleting any matching entry fails.
pub fn crates_io_delete_github_configs_for_workflow(
    base: &str,
    name: &str,
    token: &str,
    repository: &Repo,
    workflow: &str,
) -> Result<usize> {
    #[derive(Deserialize)]
    struct StoredPage {
        github_configs: Vec<StoredEntry>,
        meta: GithubConfigsMeta,
    }
    #[derive(Deserialize)]
    struct StoredEntry {
        id: i64,
        repository_owner: String,
        repository_name: String,
        workflow_filename: String,
    }
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let path = format!(
        "{}/trusted_publishing/github_configs",
        base.trim_end_matches('/')
    );
    let mut url = format!("{path}?crate={name}");
    let mut read = HashSet::from([url.clone()]);
    let mut seen = 0usize;
    let mut ids = Vec::new();
    loop {
        let body = match block(answer(&url, Some(token)))? {
            QueryReply::Body(body) => body,
            QueryReply::NotFound => bail!("GET {url}: {}", StatusCode::NOT_FOUND),
            QueryReply::BadRequest(body) => {
                bail!("GET {url}: {}: {}", StatusCode::BAD_REQUEST, refusal(&body))
            }
        };
        let page: StoredPage = serde_json::from_str(&body)
            .with_context(|| format!("crates.io trusted publishers of {name}"))?;
        if page.github_configs.is_empty() {
            break;
        }
        seen += page.github_configs.len();
        for entry in page.github_configs {
            if entry
                .repository_owner
                .eq_ignore_ascii_case(&repository.owner)
                && entry.repository_name.eq_ignore_ascii_case(&repository.name)
                && entry.workflow_filename == workflow
            {
                ids.push(entry.id);
            }
        }
        let Some(next) = page.meta.next_page.filter(|_| seen < page.meta.total) else {
            break;
        };
        url = format!("{path}{next}");
        ensure!(
            read.insert(url.clone()),
            "crates.io repeated page {url} of the trusted publishers of {name}"
        );
        ensure!(
            read.len() <= MAX_TRUSTED_PUBLISHER_PAGES,
            "crates.io offered more than {MAX_TRUSTED_PUBLISHER_PAGES} pages of the trusted publishers of {name}, the last at {url}"
        );
    }
    for id in &ids {
        let delete_url = format!("{path}/{id}");
        block(delete(&delete_url, token))?;
    }
    Ok(ids.len())
}

async fn delete(url: &str, token: &str) -> Result<()> {
    let response = client()?
        .delete(url)
        .header(AUTHORIZATION, sensitive(token)?)
        .send()
        .await
        .map_err(|error| unanswered(error, url))?;
    let status = response.status();
    if status.is_success() || status == StatusCode::NOT_FOUND {
        return Ok(());
    }
    let text = response
        .text()
        .await
        .map_err(|error| unanswered(error, url))?;
    bail!("DELETE {url}: {status}: {}", reason(&text))
}

#[derive(Deserialize)]
struct CrateResponse {
    #[serde(rename = "crate")]
    krate: CrateFields,
}

#[derive(Deserialize)]
struct CrateFields {
    trustpub_only: bool,
}

#[derive(Serialize)]
struct PatchCrateRequest {
    #[serde(rename = "crate")]
    krate: PatchCrateBody,
}

#[derive(Serialize)]
struct PatchCrateBody {
    trustpub_only: bool,
}
