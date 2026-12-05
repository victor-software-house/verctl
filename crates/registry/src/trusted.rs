use std::thread;

use anyhow::{Context, Result, bail, ensure};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use verctl_core::repo::Repo;
use verctl_core::{http_date, lookup};

use crate::http::{block, client_for, reason, sensitive, unanswered};
use crate::trustpub_only::{self, ConfigPages, FirstPageBadRequest};

/// One GitHub trusted publisher entry of a crate: the repository and the
/// workflow file whose OIDC token crates.io accepts for it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[non_exhaustive]
pub struct GithubConfig {
    /// The repository's owner, as GitHub spells it.
    pub repository_owner: String,
    /// The repository's name.
    pub repository_name: String,
    /// The calling workflow's file name under `.github/workflows/`.
    pub workflow_filename: String,
    /// The deployment environment the run must use, or `None` for any.
    pub environment: Option<String>,
}

/// What crates.io answered to a request for the trusted publishers of a crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustedPublishers {
    /// The entries, in the order crates.io lists them.
    Listed(Vec<GithubConfig>),
    /// crates.io answered 400, which is how it refuses a token whose user does
    /// not own the crate (`list_by_crate` in crates.io's
    /// `src/controllers/trustpub/github_configs/list.rs`). The refusal belongs
    /// to this crate alone, so the caller can go on to the next one.
    Refused {
        /// crates.io's reason: the `detail` of each of its errors joined by
        /// `; `, or its body when that is not an errors document.
        detail: String,
    },
}

/// The most pages of trusted publisher entries one crate is read for.
/// crates.io pages them by the default page size, and a crate has a handful,
/// so more pages than this means its paging is broken and the run stops
/// instead of reading on.
pub(crate) const MAX_TRUSTED_PUBLISHER_PAGES: usize = 100;

/// The GitHub trusted publisher entries of `name`, from the crates.io API
/// under `base`.
///
/// crates.io serves them only to an owner. `token`, an owner's API token,
/// goes in the `Authorization` header of these requests and nowhere else.
/// No URL, log line, or error contains it.
///
/// Each page's `meta.next_page` is a query string for the same path
/// (`query_with_params` in crates.io's `src/util/request_helpers.rs`). It is
/// followed until it is null, a page contains no entries, or the entries reach
/// `meta.total`. A `next_page` that leads to a page already read, and more
/// than 100 pages, are errors, because following
/// them may never end.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - `token` cannot be an HTTP header value;
/// - a request fails;
/// - the API answers with a status other than 200 or 400, such as 403 for a
///   token it does not accept, or with 404;
/// - a body is not the entries JSON;
/// - a page's `next_page` leads to a page already read, or past the page cap;
/// - a page after the first answers 400, which is a broken read and not the
///   token's refusal.
///
/// A 400 on the first page is not an error but
/// [`TrustedPublishers::Refused`]: crates.io refuses a token whose user owns
/// no such crate there.
///
/// Only an API that gave no answer is a [`lookup::Unavailable`], under the
/// conditions of [`crate::Check::lists`].
pub fn crates_io_github_configs(base: &str, name: &str, token: &str) -> Result<TrustedPublishers> {
    match trustpub_only::list_github_config_pages(
        base,
        name,
        token,
        FirstPageBadRequest::ReturnRefused,
    )? {
        ConfigPages::Listed(entries) => Ok(TrustedPublishers::Listed(entries)),
        ConfigPages::Refused(detail) => Ok(TrustedPublishers::Refused { detail }),
    }
}

/// What crates.io answered to a request to add a trusted publisher entry.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    /// 200: the entry exists now.
    Created,
    /// 409: the crate contains the most entries crates.io allows, which is 5.
    AtLimit {
        /// crates.io's reason.
        detail: String,
    },
    /// 400: crates.io refused the entry, as it does for a token whose user
    /// owns no such crate.
    Refused {
        /// crates.io's reason.
        detail: String,
    },
}

/// How often one request for a new entry is sent again after a 429, so one
/// entry takes at most 11 requests.
pub(crate) const MAX_RETRIES: usize = 10;

/// What one request to add an entry came back with.
enum HttpOutcome {
    /// An answer that ends the request.
    Answered(CreateOutcome),
    /// 429, with the `Retry-After` header's text.
    Limited(String),
}

/// Add a GitHub trusted publisher entry for `repository` and `workflow` to
/// `name`, through the crates.io API under `base`, with no environment, so a
/// run in any environment matches it.
///
/// `POST /trusted_publishing/github_configs` takes a token with the
/// `trusted-publishing` endpoint scope, which goes in the `Authorization`
/// header and nowhere else (`create` in crates.io's
/// `src/controllers/trustpub/github_configs/create.rs`). crates.io answers
/// 200, 409 for a crate that contains 5 entries, and 400 for a token whose user
/// does not own the crate.
///
/// On a 429 the call waits until the time `Retry-After` gives, as seconds or
/// as an HTTP date, and sends the request again, at most 10 times.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - `token` cannot be an HTTP header value;
/// - the request fails;
/// - the API answers with a status other than 200, 400, 409, and 429;
/// - a 429 has no `Retry-After` that is seconds or an HTTP date;
/// - the API answers 429 to the request and each of its 10 repeats, which names
///   the last `Retry-After`.
///
/// Only an API that gave no answer is a [`lookup::Unavailable`], under the
/// conditions of [`crate::Check::lists`].
pub fn crates_io_add_github_config(
    base: &str,
    name: &str,
    token: &str,
    repository: &Repo,
    workflow: &str,
) -> Result<CreateOutcome> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!(
        "{}/trusted_publishing/github_configs",
        base.trim_end_matches('/')
    );
    let body = serde_json::json!({
        "github_config": {
            "crate": name,
            "repository_owner": repository.owner,
            "repository_name": repository.name,
            "workflow_filename": workflow,
            "environment": null,
        }
    })
    .to_string();
    let mut last = String::new();
    for retry in 0..=MAX_RETRIES {
        match block(post(&url, token, &body))? {
            HttpOutcome::Answered(added) => return Ok(added),
            HttpOutcome::Limited(retry_after) => {
                let wait = http_date::wait(&retry_after).with_context(|| {
                    format!(
                        "POST {url}: {}: Retry-After {retry_after:?} is neither seconds nor an HTTP date",
                        StatusCode::TOO_MANY_REQUESTS
                    )
                })?;
                if retry < MAX_RETRIES {
                    thread::sleep(wait);
                }
                last = retry_after;
            }
        }
    }
    bail!(
        "POST {url}: {}: crates.io limited the request {} times; the last Retry-After was {last}",
        StatusCode::TOO_MANY_REQUESTS,
        MAX_RETRIES + 1
    )
}

/// One request to add an entry, with `body` as its JSON.
async fn post(url: &str, token: &str, body: &str) -> Result<HttpOutcome> {
    let response = client_for(url)?
        .post(url)
        .header(AUTHORIZATION, sensitive(token)?)
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_owned())
        .send()
        .await
        .map_err(|error| unanswered(error, url))?;
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let header = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .with_context(|| format!("POST {url}: {status} with no Retry-After header"))?;
        return Ok(HttpOutcome::Limited(header.to_owned()));
    }
    if lookup::no_answer(
        status.as_u16(),
        response
            .headers()
            .get("x-ratelimit-remaining")
            .map(HeaderValue::as_bytes),
    ) {
        return Err(lookup::unavailable(anyhow::anyhow!("POST {url}: {status}")));
    }
    let outcome = match status {
        StatusCode::OK => return Ok(HttpOutcome::Answered(CreateOutcome::Created)),
        StatusCode::CONFLICT | StatusCode::BAD_REQUEST => status,
        other => bail!("POST {url}: {other}"),
    };
    let text = response
        .text()
        .await
        .map_err(|error| unanswered(error, url))?;
    let detail = Some(reason(&text))
        .filter(|found| !found.is_empty())
        .unwrap_or_else(|| outcome.to_string());
    Ok(HttpOutcome::Answered(if outcome == StatusCode::CONFLICT {
        CreateOutcome::AtLimit { detail }
    } else {
        CreateOutcome::Refused { detail }
    }))
}

/// The paging part of the entries response.
#[derive(serde::Deserialize)]
pub(crate) struct GithubConfigsMeta {
    /// The query string of the next page, or `None` on the last.
    pub(crate) next_page: Option<String>,
    /// How many entries the crate has over every page.
    pub(crate) total: usize,
}
