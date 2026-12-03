# Enforce crates.io trusted-publishing-only mode by default

## Why

Crates bootstrapped with an API token stay open to future API-token publishes on crates.io unless `trustpub_only` is enabled via `PATCH /api/v1/crates/{name}`.
Leaving API-token publishing enabled on crates that already release through GitHub OIDC widens the blast radius of any leaked crates.io token without adding value.

## What Changes

- Add `trusted_publishing_only` (default `true`) to `.ctl/ver.yaml` at top level and per package, plus `--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) on `release trust` and `release bootstrap` as explicit opt-outs.
- Add `crates_io_trustpub_only` (`GET /api/v1/crates/{name}`) and `crates_io_set_trustpub_only` (`PATCH /api/v1/crates/{name}` with `PublishAccess::{TrustedOnly, AllowTokens}`) in `verctl-registry`, verified against crates.io's OpenAPI 3.1 schema and live `staging.crates.io` smoke workflow.
- Enforce `trustpub_only = true` by default in `verctl release trust` and `verctl release bootstrap` strictly after confirming the repository's GitHub trusted publisher entry is present, and during `bootstrap` only for newly created crates.
- Check `crate.trustpub_only` in both `verctl check registry` (public, no token) and `verctl check trust` (owner token), failing when `trusted_publishing_only` is true and a published crate still allows API-token publishes.

## Capabilities

### Modified Capabilities

- `release-checks`: Fail `check registry` and `check trust` when an existing crate has `trustpub_only = false` unless `.ctl/ver.yaml` opts out with `trusted_publishing_only: false`.
- `release-bootstrap`: Enable `trustpub_only = true` by default in `release trust` and `release bootstrap` (for newly created crates only) after confirming the trusted publisher entry, with `--allow-token-publish` and config opt-outs.

## Impact

- `verctl-core/src/config.rs`: `trusted_publishing_only` field on `Config` and `PackageSpec` plus `trusted_publishing_only_of`.
- `verctl-registry/src/trustpub_only.rs` and `openapi_contract.rs`: `GET` and `PATCH` `/api/v1/crates/{name}` client and OpenAPI 3.1 contract checks.
- `verctl-release/src/trust.rs`, `bootstrap.rs`, `first_publish.rs`, `registry_check.rs`, `trust_check.rs`, `publish.rs`: default-on `trustpub_only` enforcement and reporting.
- `verctl/src/cli.rs`, `main.rs`, `presentation.rs`, operator docs, `staging_smoke.rs`, and integration tests.
- Linked task: [`VER-167`](../../../../tasks.yaml).
