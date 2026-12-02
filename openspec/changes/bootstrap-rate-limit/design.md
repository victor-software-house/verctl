# Design: Bootstrap rate-limit trust-and-wait

## Parsing crates.io 429 timestamps from upstream source

`rust-lang/crates.io` (`src/rate_limiter.rs`) enforces a server-side `PublishNew` token bucket with `default_burst = 5` and `default_rate_seconds = 600` (10 minutes per crate).
`TooManyRequests::response` (`src/util/errors/json.rs`) formats both the `Retry-After` HTTP header and the JSON error detail using `HTTP_DATE_FORMAT = "%a, %d %b %Y %T GMT"`:

`Please try again after Wed, 02 Dec 2026 15:49:31 GMT and see https://crates.io/docs/rate-limits for more details.`

`rust-lang/cargo` (`crates/crates-io/lib.rs`, `Error::Api`) stores response headers on the error variant but omits them from its `Display` output, so `cargo publish` emits only the detail message on stderr.

`verctl-release/src/http_date.rs` parses the IMF-fixdate / RFC 2822 GMT or UTC timestamp prefix (`parse_prefix`) directly from the substring after `"try again after "` into `std::time::SystemTime` plus the exact matched timestamp slice.
Because parsing stops right after the timezone token, future wording changes after the timestamp cannot break extraction.
When `parse_prefix` returns `None` (a non-crates.io registry using another date format), `rate_limited` falls back to trimming at `" and see"`, `" or email"`, or `"\n"` for display and leaves `retry_at` unset.

## Trust-and-wait loop in `release bootstrap`

`publish::run_pending` keeps its public signature and delegates to `pub(crate) fn run_pending_with_burst` with `BurstHandling::Stop`.
`bootstrap::run` passes `BurstHandling::TrustAndWait` carrying the crates.io API URL, owner token, repository, workflow file, and an accumulator of `first_publish::Row`.

Inside `run_uploads`, a `pending_trust` buffer records each crate created since the last flush:

1. On `RateLimited` under `BurstHandling::TrustAndWait`:
   - Flush `pending_trust` via `trust::add` right away while the burst window is closed.
   - Add a 5-second clock-skew buffer to `retry_at` and compute the remaining wait against `SystemTime::now()` after `trust::add` completes.
   - When the remaining wait is at most 30 minutes and the crate has been retried fewer than 3 times, write a status line to stderr and sleep for the remaining duration.
   - Apply a 5-second floor on second or later retries for the same crate, then retry that upload.
   - Otherwise record the stop on the draft Release and return the rate-limit error (with every created crate already trusted).
2. On any other upload failure under `BurstHandling::TrustAndWait`, flush `pending_trust` before returning `Err(UploadFailure)` so created crates never stay untrusted.
3. After `run_uploads` finishes, flush any remaining `pending_trust` crates, pass all accumulated rows into `bootstrap::run`, and clear resolved proof rows via `checked.rows_after`.

## Testing

- Unit tests in `http_date.rs` verify IMF-fixdate prefix parsing across trailing prose, leap years, single-digit days, UTC/GMT, and invalid inputs.
- Unit tests in `publish.rs` verify `rate_limited` against both `" and see https://crates.io/docs/rate-limits"` and `" or email help@crates.io"`.
- Integration tests in `verctl/tests/it/first_publish.rs` verify that `release bootstrap` registers trusted publishing for crate 1 before retrying crate 2 on a 429 (using a past GMT timestamp so tests run in milliseconds).
- Those tests also check that `release bootstrap` completes the release and tag, and still trusts crate 1 if crate 2 fails fatally.
