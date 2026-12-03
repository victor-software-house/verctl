# Proposal: Proactive crates.io rate-limit pacing and batch trust in `release bootstrap`

## Why

crates.io enforces a server-side `PublishNew` leaky bucket of 5 crates, refilling 1 crate every 10 minutes (`rust-lang/crates.io`, `src/rate_limiter.rs`).
When `verctl release bootstrap` publishes a workspace with more than 5 new crates, crate 6 packages, compiles, verifies, and uploads only to fail with `429 Too Many Requests`.
Today `release bootstrap` also discards the 5 newly created crates without registering OIDC trusted publishing, and `rate_limited` fails to strip crates.io's current `and see https://crates.io/docs/rate-limits` tail.
On a rerun, those first 5 crates are already published, so they stay untrusted until the operator runs `verctl release trust` by hand.

## What Changes

- Model crates.io's `PublishNew` (burst 5, 10-minute refill from the first new crate) and `PublishUpdate` (burst 30, 1-minute refill) leaky buckets in `verctl-release/src/rate_limit.rs`.
- During `verctl release bootstrap`, pace new-crate uploads proactively before calling `cargo publish` once the local burst is empty: register trusted publishing for crates created so far, sleep until the next refill slot, and upload once with zero wasted build or `429`.
- Keep existing crate updates on the separate `PublishUpdate` bucket so they never wait behind `PublishNew`.
- Keep a reactive `429` safety net for pre-spent account buckets: extract the IMF-fixdate timestamp prefix directly from `try again after`, sync the local bucket to `retry_at - refill`, register created crates, wait, and retry.
- Register trusted publishing for already-created crates before exiting on any fatal upload error.
- Keep plain `verctl release` fail-fast on `429 Too Many Requests`.

## Capabilities

### Modified Capabilities

- `release-bootstrap`: Proactively pace new-crate creation across crates.io's burst window, register trusted publishing before every wait or fatal stop, and sync on pre-spent `429` responses.

## Impact

- `verctl-release/src/rate_limit.rs`: leaky-bucket model and IMF-fixdate prefix parser with unit tests.
- `verctl-release/src/publish.rs`: internal `BurstHandling` hook in `run_uploads` (public `run_pending` signature unchanged).
- `verctl-release/src/bootstrap.rs`: wires `BurstHandling::TrustAndWait` with both buckets and merges all batch trust rows.
- `.ctl/operator/instructions.md.jinja`, `verctl/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`: document proactive pacing and batch trust.
- Linked task: [`VER-161`](../../../../tasks.yaml). Follow-up task [`VER-162`](../../../../tasks.yaml) replaces `cargo publish` stderr parsing with direct `PUT /api/v1/crates/new` uploads reading real HTTP `429` status and `Retry-After` headers.
