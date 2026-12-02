# Proposal: Direct crates.io upload reading real HTTP status and `Retry-After` headers

## Why

Today `verctl` publishes crates by spawning `cargo publish` and inspecting its stderr text for `429 Too Many Requests`, already-published notices, and `try again after` timestamps.
`rust-lang/crates.io` (`src/util/errors/json.rs`) sends a standard `Retry-After` HTTP header and structured JSON errors on `429`, but `rust-lang/cargo` (`crates/crates-io/lib.rs`, `Error::Api`) drops response headers when formatting errors to stderr.
Relying on subprocess stderr text as the source of truth is fragile whenever crates.io or Cargo changes message wording.

## What Changes

- Package each crate locally with `cargo package` (honoring `publish.verify`, `--locked`, and workspace sibling cooldown rules), producing the normalized `.crate` tarball.
- Build the `NewCrate` publish metadata JSON directly from the normalized `Cargo.toml` and `README` inside that `.crate` archive, matching the Cargo registry Web API (`PUT /api/v1/crates/new`).
- Upload directly from `verctl-registry` via `reqwest` using Cargo's binary framing (`<le u32 json_len><json><le u32 tarball_len><tarball>`).
- Read structured HTTP status codes (`200`, `400`, `403`, `429`, `503`), the real `Retry-After` HTTP header, and JSON `errors[].detail` / `warnings` directly, eliminating stderr parsing for crates.io uploads.
- Keep `publish: [...]` custom argv overrides and alternative Cargo registries working through subprocess execution.

## Capabilities

### New Capabilities

- `crates-io-direct-upload`: Package crates with `cargo package` and upload to crates.io via `verctl-registry`'s typed HTTP client with structured status codes and `Retry-After` headers.

## Impact

- `verctl-registry`: add `publish_crate` (`PUT /api/v1/crates/new`), `NewCrate` metadata builder from `.crate` archive, and typed `PublishOutcome` (`Published { warnings }`, `AlreadyPublished`, `RateLimited { retry_after, detail }`, `ApiError { status, details }`).
- `verctl-release/src/publish.rs`: use `cargo package` + `verctl_registry::publish_crate` for stock crates.io uploads, feeding the real `Retry-After` header directly into `Bucket::sync_empty`.
- Removes `rate_limited` stderr text parsing for stock crates.io uploads.
- Linked task: [`VER-162`](../../../tasks.yaml). Mirrors the architecture of [`VER-097`](../../../tasks.yaml) (`bun pm pack` + direct npm registry upload).
