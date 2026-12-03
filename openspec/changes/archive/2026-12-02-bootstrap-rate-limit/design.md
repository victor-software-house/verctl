# Design: Proactive leaky-bucket pacing and batch trust

## Upstream rate-limit contract

`rust-lang/crates.io` (`src/rate_limiter.rs`) enforces per-user leaky buckets in `publish_limit_buckets`:

- `PublishNew`: `default_burst = 5`, `default_rate_seconds = 600` (10 minutes per crate).
- `PublishUpdate`: `default_burst = 30`, `default_rate_seconds = 60` (1 minute per crate).

No crates.io API endpoint exposes remaining bucket tokens, and no `X-RateLimit-*` headers are sent (`docs/API-DESIGN.md`).
On `429 Too Many Requests`, `TooManyRequests::response` (`src/util/errors/json.rs`) sends both a `Retry-After` header and a JSON detail message formatted with `HTTP_DATE_FORMAT = "%a, %d %b %Y %T GMT"`.
Because `rust-lang/cargo` (`crates/crates-io/lib.rs`, `Error::Api`) omits response headers from its `Display` output, `cargo publish` emits only the detail text on stderr.
Direct HTTP upload reading the real `Retry-After` header is tracked separately in [`VER-162`](../2026-12-02-crates-io-direct-upload/proposal.md).

## Client-side leaky bucket (`verctl-release/src/rate_limit.rs`)

`Bucket` mirrors crates.io's `take_token` SQL with pure `SystemTime` methods so every transition is deterministically unit-testable:

- `wait_before_publish(now, buffer) -> Option<Duration>`: refills whole elapsed intervals up to `burst`. When `tokens > 0`, returns `None`. When `tokens == 0`, returns the remaining duration until `last_refill + refill + buffer`.
- `record_published(now)`: refills first, records `last_refill = Some(now)` on the first upload (matching crates.io's initial `INSERT`), and decrements `tokens`.
- `sync_empty(retry_at)`: sets `tokens = 0` and `last_refill = retry_at - refill` when a reactive `429` reveals tokens spent before this run started.

`verctl_core::http_date::parse_prefix(rest)` extracts the fixed 29-byte RFC 9110 IMF-fixdate prefix after `"try again after "` without depending on trailing prose (`and see ...` or `or email ...`).

## Trust-and-pace upload loop

`publish::run_pending` stays unchanged and delegates to `pub(crate) fn run_pending_with_burst` with `BurstHandling::Stop`.
`bootstrap::run` passes `BurstHandling::TrustAndWait` carrying `trust::add` context, `new_crates: Bucket::publish_new()`, and `updates: Bucket::publish_update()`.

For each upload in `run_uploads`:

1. Skip pacing when the version is already listed in the sparse index (zero registry tokens consumed).
2. Before running `cargo publish`, check the bucket matching `creating` (`new_crates` vs `updates`). When empty:
   - Flush `pending_trust` via `trust::add` right away while the window is closed.
   - Recompute the remaining wait after `trust::add` completes, log one progress line to stderr, and sleep until the refill slot opens.
3. On a successful new upload (`note.is_none()`), record the upload in the matching bucket and append newly created crates to `pending_trust`.
4. On a reactive `429` (pre-spent account bucket):
   - Flush `pending_trust`, sync the matching bucket via `sync_empty(retry_at)`, and if the wait is at most 30 minutes and retries for this crate are below 3, sleep and retry.
5. On any non-retried failure, flush `pending_trust` before returning `Err(UploadFailure)`.
6. After all uploads finish, flush remaining `pending_trust` crates and clear resolved proof rows in `bootstrap::run`.
