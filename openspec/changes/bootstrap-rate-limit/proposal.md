# Proposal: Handle crates.io burst rate limits during `release bootstrap`

## Why

crates.io limits new-crate creation (`PublishNew`) to a burst of five crates, refilling at one crate every ten minutes.
When `verctl release bootstrap` publishes a workspace with more than five new crates, the sixth crate fails with `429 Too Many Requests` (`Please try again after <GMT> and see https://crates.io/docs/rate-limits for more details.`).
Today `rate_limited` does not strip the `and see` tail from that message, and `release bootstrap` exits immediately without registering trusted publishers for the five crates already created or waiting for the window to reopen.
Because a rerun sees those first five crates as already published, they stay untrusted unless the operator runs `verctl release trust` by hand.

## What Changes

- Parse both `" and see"` and `" or email"` terminators in `rate_limited` so crates.io's current 429 retry timestamp is extracted cleanly.
- Add a pure standard-library IMF-fixdate / RFC 2822 GMT timestamp parser in `verctl-release/src/http_date.rs`.
- During `verctl release bootstrap`, whenever an upload fails or hits `429 Too Many Requests`, immediately register trusted publishing (`trust::add`) for every crate created so far in the run.
- When `429 Too Many Requests` carries a parseable `retry_after` within 30 minutes, log progress to stderr, wait until `retry_after` plus a 5-second clock-skew buffer, and retry that upload automatically until the workspace finishes and the draft Release publishes.
- Keep plain `verctl release` fail-fast on `429 Too Many Requests` so CI jobs never idle waiting on rate limits.
- Update operator instructions and skill docs, and add unit and integration tests.

## Capabilities

### Modified Capabilities

- `release-bootstrap`: Register trusted publishing for created crates before any stop or rate-limit wait, and automatically wait and resume across crates.io's `PublishNew` burst windows.

## Impact

- `verctl-release/src/http_date.rs`: new private RFC 2822 / IMF-fixdate parser with unit tests.
- `verctl-release/src/publish.rs`: updated `rate_limited` parser and internal `OnRateLimit` upload loop hook (public `run_pending` signature unchanged).
- `verctl-release/src/bootstrap.rs`: wires `OnRateLimit::TrustAndWait` and merges batch trust results.
- `.ctl/operator/instructions.md.jinja`, `verctl/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`: document bootstrap rate-limit handling.
- Linked task: [`VER-161`](../../../tasks.yaml).
