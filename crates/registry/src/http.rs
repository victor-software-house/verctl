/// Post-quantum TLS host policy and client factory.
pub mod tls;

use std::thread;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Error, Result, anyhow, bail};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use tokio::runtime::Builder;
use verctl_core::{http_date, lookup};

/// How long one sparse index request may take.
const INDEX_TIMEOUT: Duration = Duration::from_secs(30);

/// The reason in a crates.io error response, `{"errors":[{"detail":"..."}]}`:
/// each non-blank `detail`, trimmed, joined by `; `. A body of another shape is
/// its own reason, trimmed, and an empty one reads as the status, so the
/// message never names an empty reason.
pub(crate) fn refusal(body: &str) -> String {
    let reason = reason(body);
    if reason.is_empty() { StatusCode::BAD_REQUEST.to_string() } else { reason }
}

/// The reason in a crates.io error response, as [`refusal`] reads it, or an
/// empty string when the response gives none.
pub(crate) fn reason(body: &str) -> String {
    serde_json::from_str::<ApiErrors>(body).map_or_else(
        |_| body.trim().to_owned(),
        |parsed| {
            parsed
                .errors
                .iter()
                .map(|error| error.detail.trim())
                .filter(|detail| !detail.is_empty())
                .collect::<Vec<_>>()
                .join("; ")
        },
    )
}

#[derive(serde::Deserialize)]
struct ApiErrors {
    errors: Vec<ApiError>,
}

/// One error in a crates.io error response.
#[derive(serde::Deserialize)]
struct ApiError {
    detail: String,
}

/// What the server at a URL answered.
pub(crate) enum QueryReply {
    /// 200, with its body.
    Body(String),
    /// 404, which the index and the API both answer for a crate they do not
    /// have.
    NotFound,
    /// 400, with its body: crates.io's refusal of a token for a crate its user
    /// does not own.
    BadRequest(String),
}

/// The body at `url`, or `None` on a 404, which the index and the API both
/// answer for a crate they do not have. A 400 is an error here: only the
/// trusted publishers request reads it as a refusal.
pub(crate) async fn fetch(url: &str, token: Option<&str>) -> Result<Option<String>> {
    match answer(url, token).await? {
        QueryReply::Body(body) => Ok(Some(body)),
        QueryReply::NotFound => Ok(None),
        QueryReply::BadRequest(_) => bail!("GET {url}: {}", StatusCode::BAD_REQUEST),
    }
}

/// What the server at `url` answered. With `token`, the request carries it as
/// its `Authorization` header, the raw token as cargo sends it, marked
/// sensitive so no debug output shows it. Any status but 200, 400, and 404 is
/// an error, a [`lookup::Unavailable`] when the server gave no answer.
pub(crate) async fn answer(url: &str, token: Option<&str>) -> Result<QueryReply> {
    let mut request = tls::http_client_for_url(url, INDEX_TIMEOUT)?.get(url);
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, sensitive(token)?);
    }
    let response = request
        .send()
        .await
        .map_err(|error| unanswered(error, url))?;
    match response.status() {
        StatusCode::OK => Ok(QueryReply::Body(
            response
                .text()
                .await
                .map_err(|error| unanswered(error, url))?,
        )),
        StatusCode::NOT_FOUND => Ok(QueryReply::NotFound),
        StatusCode::BAD_REQUEST => Ok(QueryReply::BadRequest(
            response
                .text()
                .await
                .map_err(|error| unanswered(error, url))?,
        )),
        status
            if lookup::no_answer(
                status.as_u16(),
                response
                    .headers()
                    .get("x-ratelimit-remaining")
                    .map(HeaderValue::as_bytes),
            ) =>
        {
            Err(lookup::unavailable(anyhow::anyhow!("GET {url}: {status}")))
        }
        status => bail!("GET {url}: {status}"),
    }
}

/// The HTTP client every crates.io request uses, enforcing the active PQ TLS
/// policy for `url`.
pub(crate) fn client_for(url: &str) -> Result<reqwest::Client> {
    tls::http_client_for_url(url, INDEX_TIMEOUT)
}

/// `token` as an `Authorization` value, the raw token as cargo sends it,
/// marked sensitive so no debug output shows it.
pub(crate) fn sensitive(token: &str) -> Result<HeaderValue> {
    let mut value = HeaderValue::from_str(token)
        .context("the crates.io token contains a character an HTTP header cannot carry")?;
    value.set_sensitive(true);
    Ok(value)
}

/// `error` from a request to `url`, marked as a [`lookup::Unavailable`] when
/// the index gave no answer. The request could not connect, which covers DNS,
/// or it timed out. Or the body broke off while it was read: a reset, or a
/// timeout reqwest 0.13 reports as a body error.
pub(crate) fn unanswered(error: reqwest::Error, url: &str) -> Error {
    let no_answer = error.is_connect() || error.is_timeout() || error.is_body();
    let error = Error::new(error).context(format!("GET {url}"));
    if no_answer { lookup::unavailable(error) } else { error }
}

/// Automated clients must identify themselves to crates.io, as its
/// [data access policy] requires.
///
/// [data access policy]: https://crates.io/data-access
pub(crate) fn user_agent() -> String {
    format!(
        "verctl/{} (+{})",
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_REPOSITORY")
    )
}

pub(crate) fn parse_retry_after(raw: &str) -> Option<SystemTime> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(seconds) = trimmed.parse::<u64>() {
        return SystemTime::now().checked_add(Duration::from_secs(seconds));
    }
    http_date::parse(trimmed)
}

pub(crate) fn block<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?
        .block_on(future)
}

/// Fetch `url` with the shared `verctl` HTTP client (applying the active PQ
/// TLS policy) and return its UTF-8 body, failing on any non-2xx status.
pub(crate) fn fetch_text(url: &str) -> Result<String> {
    fetch_text_resilient(url, 1, Duration::ZERO)
}

/// Fetch `url` with up to `max_attempts` bounded retries on transient
/// transport failures and HTTP `408`/`429`/`5xx` statuses.
///
/// Transient failures return [`lookup::Unavailable`] so scheduled contract
/// workflows separate upstream outages from genuine schema drift.
pub(crate) fn fetch_text_resilient(
    url: &str,
    max_attempts: usize,
    base_delay: Duration,
) -> Result<String> {
    let attempts = max_attempts.max(1);
    let mut last_error: Option<Error> = None;
    for attempt in 0..attempts {
        match fetch_text_once(url) {
            Ok(body) => return Ok(body),
            Err(err) if err.is::<lookup::Unavailable>() => {
                last_error = Some(err);
                if attempt + 1 < attempts && !base_delay.is_zero() {
                    let shift = u32::try_from(attempt).unwrap_or(0);
                    let factor = 1_u32.checked_shl(shift).unwrap_or(u32::MAX);
                    thread::sleep(base_delay.saturating_mul(factor));
                }
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_error.unwrap_or_else(|| lookup::unavailable(anyhow!("GET {url}: no attempts"))))
}

fn fetch_text_once(url: &str) -> Result<String> {
    block(async move {
        let response = tls::http_client_for_url(url, INDEX_TIMEOUT)?
            .get(url)
            .send()
            .await
            .map_err(|error| unanswered(error, url))?;
        let status = response.status();
        if status == StatusCode::REQUEST_TIMEOUT
            || status == StatusCode::TOO_MANY_REQUESTS
            || status.is_server_error()
        {
            return Err(lookup::unavailable(anyhow!("GET {url}: {status}")));
        }
        if !status.is_success() {
            bail!("GET {url}: {status}");
        }
        response
            .text()
            .await
            .map_err(|error| unanswered(error, url))
    })
}
