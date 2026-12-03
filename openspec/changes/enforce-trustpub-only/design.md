# Design

## Context

`rust-lang/crates.io` exposes crate-level trusted-publishing-only enforcement:

- `GET /api/v1/crates/{name}` is public (no auth) and returns `crate.trustpub_only: bool`.
- `PATCH /api/v1/crates/{name}` with `{"crate": {"trustpub_only": true}}` requires `EndpointScope::TrustedPublishing` (the same `VERCTL_OWNER_TOKEN` scope `verctl release trust` already uses), rejects legacy tokens, is server-side idempotent, and is not rate-limited by `LimitedAction`.

`trustpub_only` is per crate, not per workspace.
A newly added crate in an existing workspace still requires a one-time API-token publish during `release bootstrap` before its trusted publisher config can be attached and `trustpub_only = true` enabled.

## Goals / Non-Goals

**Goals:**

- Default to `trusted_publishing_only: true` in `.ctl/ver.yaml`, overridable at top level or per package, and overridable per invocation via `--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) on `release trust` and `release bootstrap`.
- Guarantee `trustpub_only = true` is set only after the repository's GitHub trusted publisher entry is verified or created, so a crate can never be locked out of publishing.
- Scope `release bootstrap` strictly to newly created crates so existing workspace members enforcing `trustpub_only` are never republished locally.
- Enforce `crate.trustpub_only == true` in both `verctl check registry` (unauthenticated, runs in every PR CI) and `verctl check trust` (authenticated audit).
- Prove wire compatibility against crates.io's OpenAPI 3.1 schema and live `staging.crates.io`.

**Non-Goals:**

- Automatically toggling `trustpub_only` off (except in the `staging.crates.io` smoke test's cleanup step so repeat smoke runs can publish with `STAGING_CRATES_IO_TOKEN`).

## Decisions

### 1. Typed config and policy types

- `Config.trusted_publishing_only: bool` defaults to `true`.
- `PackageSpec.trusted_publishing_only: Option<bool>` overrides top-level when set.
- `Config::trusted_publishing_only_of(&self, spec: &PackageSpec) -> bool` resolves the effective setting.
- `verctl_registry::PublishAccess::{TrustedOnly, AllowTokens}` avoids boolean parameters on `crates_io_set_trustpub_only`.
- `verctl_release::first_publish::TrustpubPolicy::{Enforce, Skip}` controls whether `release trust` / `release bootstrap` send `PATCH /api/v1/crates/{name}`.
- `verctl_release::registry_check::TrustpubOnly::{Enforced, Unprotected, Allowed}` couples crates.io's `trustpub_only` state with the repository's policy in one typed enum.

### 2. Ordering in `release trust` and `release bootstrap`

In `trust::entry`:

1. Read `crates_io_trustpub_only(api, name)` to verify the crate exists and inspect its current `trustpub_only` value.
2. List existing GitHub trusted publisher configs (`crates_io_github_configs`).
3. If no entry matches `<repo>` and `release_workflow`, add it first (`crates_io_add_github_config`). On any failure, return `State::Failed` immediately without calling `PATCH`.
4. Once the entry is confirmed present, if `policy == TrustpubPolicy::Enforce` and `current == false`:
   - Under `--dry-run`: return `State::WouldAdd` (if entry was also missing) or `State::WouldEnforce` (if entry already existed).
   - Under apply: call `crates_io_set_trustpub_only(..., PublishAccess::TrustedOnly)` and return `State::Added` (entry newly added and enforced) or `State::Enforced` (entry already existed and is now enforced).

### 3. Checking in `check registry` and `check trust`

- `check registry` reads `crates_io_trustpub_only` for each present crate and fails with a direct fix (`run verctl release trust <name>` or set `trusted_publishing_only: false`) whenever `TrustpubOnly::Unprotected`.
- `check trust` checks `crates_io_trustpub_only` after confirming the GitHub config entry and reports `State::AllowsTokens` (failing with the same fix) when `trusted_publishing_only` is required and `trustpub_only` is false.

### 4. Semver and rollout ordering

Adding `TrustpubOnly` to `registry_check::State::Present`, `AllowsTokens` to `trust_check::State`, and `Enforced`/`WouldEnforce` to `first_publish::State` changes closed public report types, so the release carries a `patch!` fragment.
All existing crates using `verctl` and OIDC trusted publishing are rolled out once with `verctl release trust` before consumer repositories adopt the new `verctl` release.
