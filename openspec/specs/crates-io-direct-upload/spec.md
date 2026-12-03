# `crates-io-direct-upload` Specification

## Purpose

Direct crates.io crate uploads (`PUT /api/v1/crates/new`) via `crates-io` over `reqwest` after packaging `.crate` archives once with `cargo package`.

## Requirements

### Requirement: Stock crates.io uploads package locally and upload via `crates-io` + `reqwest`

For a stock Cargo package targeting crates.io with an environment token, `verctl release` SHALL build the `.crate` archive once with `cargo package` and upload it through `crates-io` (`PUT <crates-io-api>/crates/new`) over `verctl-registry`'s `reqwest` transport.
Custom `publish` commands and non-crates.io registries SHALL continue using subprocess execution.

#### Scenario: Uploading a workspace member to crates.io

- **WHEN** `verctl release` uploads a stock crates.io member with a registry token
- **THEN** it runs `cargo package` once with the package's `--locked` and verify options
- **AND** sends `PUT <crates-io-api>/crates/new` with `NewCrate` metadata built from the packaged `.crate` archive and surfaces any returned registry warnings

### Requirement: Rate limits read HTTP status `429` and the `Retry-After` header

When `PUT <crates-io-api>/crates/new` answers with HTTP `429 Too Many Requests`, `verctl-registry` SHALL read the `Retry-After` HTTP header directly (supporting both RFC 9110 IMF-fixdate and integer delta seconds).
`release bootstrap` SHALL trust created crates, sync its local bucket to that instant, wait, and re-upload the already-packaged `.crate` bytes without running `cargo package` again.

#### Scenario: 429 with `Retry-After` header retries without re-packaging

- **WHEN** `PUT <crates-io-api>/crates/new` returns HTTP `429` with `Retry-After: Sat, 19 Oct 2024 01:23:45 GMT` on the first upload and `200 OK` on the second
- **THEN** `verctl` reads the retry instant from the `Retry-After` header
- **AND** retries `PUT <crates-io-api>/crates/new` without invoking `cargo package` a second time
