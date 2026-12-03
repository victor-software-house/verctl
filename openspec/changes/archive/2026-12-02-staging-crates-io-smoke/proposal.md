# Proposal: Live `staging.crates.io` end-to-end smoke check

## Why

Offline `wiremock` tests and OpenAPI schema checks catch client bugs and documented REST breaks.
Only a live run against `https://staging.crates.io` proves full wire compatibility with `rust-lang/crates.io`'s live server deployment, including binary `PUT /api/v1/crates/new`, `Retry-After` headers, sparse-index updates, and trusted-publishing endpoints.

## What Changes

- Add a `workflow_dispatch` (and optional scheduled) smoke workflow that runs `verctl` against `https://staging.crates.io/api/v1` and `https://index.staging.crates.io` using a throwaway test crate fixture and a dedicated staging API token secret (`STAGING_CRATES_IO_TOKEN`).
- Verify `verctl check registry`, `verctl check trust`, `verctl release --dry-run`, and a real direct HTTP publish (`verctl release --new`) + `verctl release trust` against `staging.crates.io`.
- Document the staging token setup and how to trigger the smoke check before cutting any stable release.

## Capabilities

### New Capabilities

- `staging-crates-io-smoke`: Live end-to-end verification of `verctl` publish, sparse-index lookup, and trusted-publishing operations against `staging.crates.io`.

## Impact

- `.github/workflows/staging-smoke.yml`: manual / scheduled workflow using `STAGING_CRATES_IO_TOKEN` (no production crates.io credentials).
- Runs zero jobs on normal PRs; passes `lint:workflows`, `lint:workflow-policy`, and `policy`.
- Linked task: [`VER-165`](../../../../tasks.yaml).
