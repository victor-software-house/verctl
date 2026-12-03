# Proposal: Direct crates.io upload using official `crates-io` 0.41.5 and `reqwest`

## Why

Today `verctl` publishes stock crates.io packages by spawning `cargo publish` and inspecting stderr text for `429 Too Many Requests`, already-published notices, and retry timestamps.
`rust-lang/crates.io` (`src/util/errors/json.rs`) sends a standard `Retry-After` HTTP header and structured JSON errors, but `rust-lang/cargo`'s `crates_io::Error::Api` drops `headers` in its `Display` output.
Meanwhile, Cargo's official `crates-io` crate (`0.41.5`) is transport-agnostic (`pub trait HttpClient`) with zero `curl` or `openssl` dependencies, exposes `Error::Api { code, headers, errors }` with full headers intact, and keeps `NewCrate` schema updates compile-time checked via Renovate.

## What Changes

- Add official transport-agnostic `crates-io` (`0.41.5`) to `verctl-registry` with our own `reqwest` `HttpClient` adapter (reusing existing workspace crates, zero `curl`/`openssl`).
- Package stock crates.io crates once locally via `cargo package` (preserving `--locked`, `--no-verify`, and `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` for locked workspace siblings).
- Read normalized `Cargo.toml` and optional `README` from the `.crate` archive (extraction method chosen from benchmark data comparing system `tar` vs pure-Rust `flate2` + `tar`) and construct `crates_io::NewCrate`.
- Upload via `crates_io::Registry::publish` (`PUT <api>/crates/new`), returning typed `PublishOutcome` (`Published { warnings }`, `AlreadyPublished`, `RateLimited { retry_after, retry_at, detail }`) from real HTTP status codes and `Retry-After` headers.
- Surface crates.io `Warnings` and handle `cargo_compat` `200 OK` JSON `"errors"` cleanly; on `429` retry during `release bootstrap`, re-upload the already-packaged `.crate` bytes without re-packaging.
- Keep custom `publish: [...]` overrides and non-crates.io registries on subprocess execution.

## Capabilities

### New Capabilities

- `crates-io-direct-upload`: Package stock crates.io packages with `cargo package` and upload via `crates-io` 0.41.5 + `reqwest` reading real HTTP `429`, `Retry-After`, and `Warnings`.

## Impact

- `Cargo.toml`, `verctl-registry/Cargo.toml`: add `crates-io = "0.41.5"` (and `flate2`/`tar` only if benchmark favors pure Rust).
- `verctl-registry/src/publish.rs`: `reqwest` `HttpClient` adapter, `.crate` metadata reader, `crates_io_publish`, and unit/wiremock tests.
- `verctl-release/src/publish.rs`: stock crates.io upload path using `cargo package` + `verctl_registry::publish::crates_io_publish`, feeding real `Retry-After` into `rate_limit::Bucket::sync_empty`.
- Linked task: [`VER-162`](../../../../tasks.yaml). Parity and OpenAPI compliance follow in [`VER-163`](../../../../tasks.yaml) and [`VER-164`](../../../../tasks.yaml).
