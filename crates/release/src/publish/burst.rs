use std::{
    collections::BTreeMap,
    error::Error,
    fmt,
    io::{self, Write},
    thread,
    time::{Duration, SystemTime},
};

use verctl_core::http_date;
use verctl_github as github;

use crate::{
    Writes,
    first_publish::{self, TrustpubPolicy},
    rate_limit::Bucket,
    trust,
};

/// Safety buffer added past crates.io's refill boundary or `try again after`
/// timestamp to absorb clock skew before publishing.
const RATE_LIMIT_BUFFER: Duration = Duration::from_secs(5);

/// Maximum single wait `release bootstrap` sleeps on a `429 Too Many Requests`
/// response. crates.io's `PublishNew` bucket refills at one crate per 10
/// minutes (`rust-lang/crates.io`, `src/rate_limiter.rs`).
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_mins(30);

/// Maximum `429 Too Many Requests` retries `release bootstrap` performs for one
/// crate before stopping.
const MAX_RATE_LIMIT_RETRIES: u8 = 3;

/// Which crates.io leaky-bucket publish action an upload consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CrateSlot {
    /// First-time creation of a new crate (`PublishNew`: 5 / 10m).
    New,
    /// New version of an existing crate (`PublishUpdate`: 30 / 1m).
    Update,
}

/// How `release` paces crates.io publish bursts and handles `429` or failures.
#[derive(Debug)]
pub(crate) enum BurstHandling<'a> {
    /// Standard `release`: paces `PublishUpdate` (30 / 1m) proactively for
    /// large workspaces, and fails fast on any reactive `429`.
    ReleaseOnly {
        /// Local mirror of crates.io's `PublishUpdate` leaky bucket.
        updates: Bucket,
    },
    /// `release bootstrap`: paces both `PublishNew` (5 / 10m) and
    /// `PublishUpdate` (30 / 1m) proactively, flushes trusted publishing for
    /// created crates before every wait or stop, and syncs on pre-spent `429`s.
    TrustAndWait(BootstrapWait<'a>),
}

/// Context `release bootstrap` uses to pace bursts and register trusted
/// publishing for created crates before waiting or stopping.
#[derive(Debug)]
pub(crate) struct BootstrapWait<'a> {
    pub(crate) api: &'a str,
    pub(crate) owner_token: &'a str,
    pub(crate) repository: &'a github::Repo,
    pub(crate) workflow: &'a str,
    pub(crate) trusted: &'a mut Vec<first_publish::Row>,
    pub(crate) policies: &'a BTreeMap<String, TrustpubPolicy>,
    pub(crate) new_crates: Bucket,
    pub(crate) updates: Bucket,
}

/// What `run_uploads` does after a single upload attempt fails.
pub(super) enum UploadStep {
    Retry(Duration),
    Stop,
}

impl BootstrapWait<'_> {
    pub(super) fn flush_created(&mut self, pending_trust: &mut Vec<String>) -> usize {
        if pending_trust.is_empty() {
            return 0;
        }
        let items: Vec<(&str, TrustpubPolicy)> = pending_trust
            .iter()
            .map(|name| {
                let policy = self
                    .policies
                    .get(name)
                    .copied()
                    .unwrap_or(TrustpubPolicy::Enforce);
                (name.as_str(), policy)
            })
            .collect();
        let rows = trust::add(
            &items,
            self.api,
            self.owner_token,
            self.repository,
            self.workflow,
            Writes::Apply,
        );
        let count = pending_trust.len();
        self.trusted.extend(rows);
        pending_trust.clear();
        count
    }

    const fn bucket_mut(&mut self, slot: CrateSlot) -> &mut Bucket {
        match slot {
            CrateSlot::New => &mut self.new_crates,
            CrateSlot::Update => &mut self.updates,
        }
    }
}

impl BurstHandling<'_> {
    /// Default burst handling for plain `verctl release`.
    #[must_use]
    pub(crate) const fn release_only() -> Self {
        Self::ReleaseOnly {
            updates: Bucket::publish_update(),
        }
    }

    /// Flush any created crates that have not yet received a trusted
    /// publisher entry.
    pub(super) fn flush_created(&mut self, pending_trust: &mut Vec<String>) -> usize {
        match self {
            Self::ReleaseOnly { updates: _ } => {
                pending_trust.clear();
                0
            }
            Self::TrustAndWait(wait) => wait.flush_created(pending_trust),
        }
    }

    /// Proactively pace before starting a crates.io upload when the matching
    /// local leaky bucket is empty, flushing trusted publishing first under
    /// `release bootstrap`.
    pub(super) fn before_publish(
        &mut self,
        coord: &str,
        slot: CrateSlot,
        pending_trust: &mut Vec<String>,
    ) {
        match self {
            Self::ReleaseOnly { updates } => {
                if slot != CrateSlot::Update {
                    return;
                }
                if let Some(delay) =
                    updates.wait_before_publish(SystemTime::now(), RATE_LIMIT_BUFFER)
                {
                    let wait_text = format_wait(delay);
                    let _ = writeln!(
                        io::stderr(),
                        "verctl: crates.io update burst ({burst} per {refill}) reached before {coord}; waiting {wait_text}",
                        burst = updates.burst(),
                        refill = format_wait(updates.refill()),
                    );
                    if !delay.is_zero() {
                        thread::sleep(delay);
                    }
                }
            }
            Self::TrustAndWait(wait) => {
                if wait
                    .bucket_mut(slot)
                    .wait_before_publish(SystemTime::now(), RATE_LIMIT_BUFFER)
                    .is_some()
                {
                    let trusted_count = wait.flush_created(pending_trust);
                    let bucket = wait.bucket_mut(slot);
                    if let Some(delay) =
                        bucket.wait_before_publish(SystemTime::now(), RATE_LIMIT_BUFFER)
                    {
                        let label = match slot {
                            CrateSlot::New => "new-crate",
                            CrateSlot::Update => "update",
                        };
                        let wait_text = format_wait(delay);
                        let burst = bucket.burst();
                        let refill = format_wait(bucket.refill());
                        if trusted_count > 0 {
                            let _ = writeln!(
                                io::stderr(),
                                "verctl: crates.io {label} burst ({burst} per {refill}) reached before {coord}; registered trusted publishing for {trusted_count} crate(s), waiting {wait_text}",
                            );
                        } else {
                            let _ = writeln!(
                                io::stderr(),
                                "verctl: crates.io {label} burst ({burst} per {refill}) reached before {coord}; waiting {wait_text}",
                            );
                        }
                        if !delay.is_zero() {
                            thread::sleep(delay);
                        }
                    }
                }
            }
        }
    }

    /// Record a completed crates.io upload in the matching leaky bucket.
    pub(super) fn record_published(&mut self, slot: CrateSlot) {
        let now = SystemTime::now();
        match self {
            Self::ReleaseOnly { updates } => {
                if slot == CrateSlot::Update {
                    updates.record_published(now);
                }
            }
            Self::TrustAndWait(wait) => wait.bucket_mut(slot).record_published(now),
        }
    }

    /// Handle a failed upload attempt: flush created crates under bootstrap,
    /// sync the local bucket on a pre-spent crates.io `429`, and decide whether
    /// to wait and retry or stop the run.
    pub(super) fn handle_failure(
        &mut self,
        error: &anyhow::Error,
        slot: CrateSlot,
        pending_trust: &mut Vec<String>,
        attempts: u8,
    ) -> UploadStep {
        let Self::TrustAndWait(wait) = self else {
            return UploadStep::Stop;
        };
        let trusted_count = wait.flush_created(pending_trust);
        let retry = (attempts < MAX_RATE_LIMIT_RETRIES)
            .then(|| error.downcast_ref::<RateLimited>())
            .flatten()
            .and_then(|limited| limited.limit.retry_at.map(|retry_at| (limited, retry_at)))
            .and_then(|(limited, retry_at)| {
                wait.bucket_mut(slot).sync_empty(retry_at);
                let target = retry_at.checked_add(RATE_LIMIT_BUFFER).unwrap_or(retry_at);
                let remaining = target
                    .duration_since(SystemTime::now())
                    .unwrap_or(Duration::ZERO);
                (remaining <= MAX_RATE_LIMIT_WAIT).then_some((limited, remaining))
            });
        retry.map_or(UploadStep::Stop, |(limited, remaining)| {
            let delay = if attempts > 0 {
                remaining.max(RATE_LIMIT_BUFFER)
            } else {
                remaining
            };
            let wait_text = format_wait(delay);
            if trusted_count > 0 {
                let _ = writeln!(
                    io::stderr(),
                    "verctl: {coord} hit crates.io rate limit ({limit}); registered trusted publishing for {trusted_count} crate(s), waiting {wait_text} before retrying",
                    coord = limited.coord,
                    limit = limited.limit,
                );
            } else {
                let _ = writeln!(
                    io::stderr(),
                    "verctl: {coord} hit crates.io rate limit ({limit}); waiting {wait_text} before retrying",
                    coord = limited.coord,
                    limit = limited.limit,
                );
            }
            UploadStep::Retry(delay)
        })
    }
}

/// Format a rate-limit wait duration for stderr progress output.
fn format_wait(delay: Duration) -> String {
    let secs = delay.as_secs();
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// The cause a stop record gives for a registry rate limit.
pub(super) const RATE_LIMIT: &str = "429 Too Many Requests";

/// What a registry reported when it refused an upload for its rate limit.
#[derive(Debug)]
pub(super) struct RateLimit {
    /// The time it gave after "try again after", or `None` when it gave the
    /// status alone.
    pub(super) retry_after: Option<String>,
    /// The parsed [`SystemTime`] of `retry_after` when it is an IMF-fixdate or
    /// RFC 2822 GMT/UTC timestamp.
    pub(super) retry_at: Option<SystemTime>,
}

impl fmt::Display for RateLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.retry_after {
            Some(time) => write!(f, "try again after {time}"),
            None => f.write_str(RATE_LIMIT),
        }
    }
}

/// An upload the registry's rate limit stopped.
#[derive(Debug)]
pub(super) struct RateLimited {
    /// The package and version, as `name@version`.
    pub(super) coord: String,
    /// What the registry reported.
    pub(super) limit: RateLimit,
}

impl fmt::Display for RateLimited {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{coord}: the registry's rate limit stopped the upload ({limit}). No tag exists until the draft Release is published, after the last upload. Rerun release then: it skips every crate the registry already lists.",
            coord = self.coord,
            limit = self.limit
        )
    }
}

impl Error for RateLimited {}

/// What a registry reported when it refused an upload for its rate limit, or
/// `None` when `message` is no rate limit.
///
/// `rust-lang/crates.io` (`src/util/errors/json.rs`, `TooManyRequests`) answers
/// with status 429 and `"Please try again after <IMF-fixdate> and see ..."`
/// linking the [rate limits] page (older responses used `" or email ..."`).
/// Parsing the IMF-fixdate prefix directly avoids depending on trailing prose.
///
/// [rate limits]: https://crates.io/docs/rate-limits
pub(super) fn rate_limited(message: &str) -> Option<RateLimit> {
    let lower = message.to_ascii_lowercase();
    if !lower.contains("too many requests") {
        return None;
    }
    let marker = "try again after ";
    let rest = lower
        .find(marker)
        .and_then(|at| message.get(at + marker.len()..));
    let limit = rest.map_or(
        RateLimit {
            retry_after: None,
            retry_at: None,
        },
        |rest| {
            http_date::parse_prefix(rest).map_or_else(
                || {
                    let end = [" and see", " or email", "\n"]
                        .iter()
                        .filter_map(|stop| rest.find(stop))
                        .min()
                        .unwrap_or(rest.len());
                    RateLimit {
                        retry_after: Some(
                            rest.get(..end)
                                .unwrap_or(rest)
                                .trim()
                                .trim_end_matches('.')
                                .to_owned(),
                        ),
                        retry_at: None,
                    }
                },
                |(instant, matched)| RateLimit {
                    retry_after: Some(matched.to_owned()),
                    retry_at: Some(instant),
                },
            )
        },
    );
    Some(limit)
}

pub(super) fn already_published(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("already uploaded")
        || lower.contains("already exists")
        || lower.contains("cannot be republished")
        || lower.contains("previously published")
        || lower.contains("tolerate-republish")
        || lower.contains("version already exists")
}
