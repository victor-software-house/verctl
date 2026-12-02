//! Local mirror of crates.io's per-user leaky-bucket publish rate limits.
//!
//! `rust-lang/crates.io` (`src/rate_limiter.rs`) enforces two publish buckets:
//!
//! - `LimitedAction::PublishNew`: burst of 5 new crates, refilling 1 token
//!   every 10 minutes (600 seconds).
//! - `LimitedAction::PublishUpdate`: burst of 30 existing-crate updates,
//!   refilling 1 token every 1 minute (60 seconds).
//!
//! No crates.io API endpoint exposes remaining bucket tokens.
//! `verctl` tracks both buckets locally during a run to pace uploads
//! proactively before calling `cargo publish`, and syncs from crates.io's
//! retry time if a pre-spent account bucket still triggers `429 Too Many
//! Requests`.

use std::time::{Duration, SystemTime};

/// Default burst size for crates.io `LimitedAction::PublishNew`.
pub(crate) const PUBLISH_NEW_BURST: u32 = 5;

/// Default refill interval for crates.io `LimitedAction::PublishNew`.
pub(crate) const PUBLISH_NEW_REFILL: Duration = Duration::from_mins(10);

/// Default burst size for crates.io `LimitedAction::PublishUpdate`.
pub(crate) const PUBLISH_UPDATE_BURST: u32 = 30;

/// Default refill interval for crates.io `LimitedAction::PublishUpdate`.
pub(crate) const PUBLISH_UPDATE_REFILL: Duration = Duration::from_mins(1);

/// Leaky bucket matching crates.io's `take_token` semantics.
#[derive(Debug, Clone)]
pub(crate) struct Bucket {
    burst: u32,
    refill: Duration,
    tokens: u32,
    last_refill: Option<SystemTime>,
}

impl Bucket {
    /// Bucket configured with crates.io's `PublishNew` defaults (5 / 10m).
    #[must_use]
    pub(crate) const fn publish_new() -> Self {
        Self::new(PUBLISH_NEW_BURST, PUBLISH_NEW_REFILL)
    }

    /// Bucket configured with crates.io's `PublishUpdate` defaults (30 / 1m).
    #[must_use]
    pub(crate) const fn publish_update() -> Self {
        Self::new(PUBLISH_UPDATE_BURST, PUBLISH_UPDATE_REFILL)
    }

    /// Create a full bucket with `burst` tokens refilling every `refill`.
    #[must_use]
    pub(crate) const fn new(burst: u32, refill: Duration) -> Self {
        Self {
            burst,
            refill,
            tokens: burst,
            last_refill: None,
        }
    }

    /// The configured burst size.
    #[must_use]
    pub(crate) const fn burst(&self) -> u32 {
        self.burst
    }

    /// The configured refill interval.
    #[must_use]
    pub(crate) const fn refill(&self) -> Duration {
        self.refill
    }

    /// How long to wait before the next upload, or `None` when a token is
    /// available right now.
    ///
    /// Adds `buffer` past the nominal refill boundary to absorb client/server
    /// clock skew.
    #[must_use]
    pub(crate) fn wait_before_publish(
        &mut self,
        now: SystemTime,
        buffer: Duration,
    ) -> Option<Duration> {
        self.refill_at(now);
        if self.tokens > 0 {
            return None;
        }
        let anchor = self.last_refill.unwrap_or(now);
        let next_slot = anchor
            .checked_add(self.refill)
            .and_then(|slot| slot.checked_add(buffer))
            .unwrap_or(now);
        Some(next_slot.duration_since(now).unwrap_or(Duration::ZERO))
    }

    /// Record a completed upload at `now`, consuming one token and anchoring
    /// `last_refill` on the first upload (matching crates.io's `INSERT`).
    pub(crate) fn record_published(&mut self, now: SystemTime) {
        self.refill_at(now);
        if self.last_refill.is_none() {
            self.last_refill = Some(now);
        }
        self.tokens = self.tokens.saturating_sub(1);
    }

    /// Synchronize the bucket after a server `429` naming `retry_at` revealed
    /// that tokens were spent before this run began.
    pub(crate) fn sync_empty(&mut self, retry_at: SystemTime) {
        self.tokens = 0;
        self.last_refill = retry_at.checked_sub(self.refill);
    }

    fn refill_at(&mut self, now: SystemTime) {
        let Some(anchor) = self.last_refill else {
            return;
        };
        let refill_secs = self.refill.as_secs();
        if refill_secs == 0 {
            self.tokens = self.burst;
            self.last_refill = Some(now);
            return;
        }
        let elapsed = now.duration_since(anchor).unwrap_or(Duration::ZERO);
        let added = elapsed.as_secs() / refill_secs;
        if added == 0 {
            return;
        }
        let added_u32 = u32::try_from(added).unwrap_or(u32::MAX);
        self.tokens = self.tokens.saturating_add(added_u32).min(self.burst);
        let advance = Duration::from_secs(added.saturating_mul(refill_secs));
        self.last_refill = anchor.checked_add(advance);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::Bucket;

    #[test]
    fn publish_new_allows_five_then_paces_from_first_upload() {
        let buffer = Duration::from_secs(5);
        let t0 = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let mut bucket = Bucket::publish_new();

        for i in 0..5_u64 {
            let at = t0 + Duration::from_secs(i * 15);
            assert_eq!(bucket.wait_before_publish(at, buffer), None);
            bucket.record_published(at);
        }

        let after_five = t0 + Duration::from_secs(75);
        assert_eq!(
            bucket.wait_before_publish(after_five, buffer),
            Some(Duration::from_secs(600 - 75 + 5))
        );

        let slot_six = t0 + Duration::from_secs(605);
        assert_eq!(bucket.wait_before_publish(slot_six, buffer), None);
        bucket.record_published(slot_six);

        assert_eq!(
            bucket.wait_before_publish(slot_six + Duration::from_secs(10), buffer),
            Some(Duration::from_secs(600 - 15 + 5))
        );
    }

    #[test]
    fn publish_update_allows_thirty_then_paces_at_one_minute() {
        let buffer = Duration::from_secs(5);
        let t0 = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let mut bucket = Bucket::publish_update();

        for _ in 0..30 {
            assert_eq!(bucket.wait_before_publish(t0, buffer), None);
            bucket.record_published(t0);
        }
        assert_eq!(
            bucket.wait_before_publish(t0 + Duration::from_secs(20), buffer),
            Some(Duration::from_secs(45))
        );
        assert_eq!(
            bucket.wait_before_publish(t0 + Duration::from_secs(65), buffer),
            None
        );
    }

    #[test]
    fn sync_empty_aligns_bucket_to_authoritative_retry_time() {
        let buffer = Duration::from_secs(5);
        let t0 = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let retry_at = t0 + Duration::from_secs(240);
        let mut bucket = Bucket::publish_new();

        bucket.sync_empty(retry_at);
        assert_eq!(
            bucket.wait_before_publish(t0, buffer),
            Some(Duration::from_secs(245))
        );
        assert_eq!(bucket.wait_before_publish(retry_at + buffer, buffer), None);
        bucket.record_published(retry_at + buffer);
        assert_eq!(
            bucket.wait_before_publish(retry_at + Duration::from_secs(10), buffer),
            Some(Duration::from_secs(595))
        );
    }

    #[test]
    fn idle_bucket_refills_up_to_burst_cap() {
        let buffer = Duration::from_secs(5);
        let t0 = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let mut bucket = Bucket::publish_new();
        for _ in 0..5 {
            bucket.record_published(t0);
        }
        let hours_later = t0 + Duration::from_secs(7_200);
        for _ in 0..5 {
            assert_eq!(bucket.wait_before_publish(hours_later, buffer), None);
            bucket.record_published(hours_later);
        }
        assert!(bucket.wait_before_publish(hours_later, buffer).is_some());
    }
}
