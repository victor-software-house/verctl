## ADDED Requirements

### Requirement: Stock crates.io uploads package locally and upload via HTTP

For a stock Cargo package targeting crates.io, `verctl release` SHALL build the `.crate` archive with `cargo package` and upload the framed `NewCrate` JSON and tarball bytes directly to `PUT <crates-io-api>/crates/new`.
Custom `publish` commands and non-crates.io registries SHALL continue using subprocess execution.

#### Scenario: Uploading a workspace member to crates.io

- **WHEN** `verctl release` uploads a stock crates.io member
- **THEN** it runs `cargo package` with the package's `--locked` and verify options
- **AND** sends `PUT <crates-io-api>/crates/new` with the `NewCrate` JSON built from the packaged `Cargo.toml` and the `.crate` bytes

### Requirement: Rate limits read HTTP status `429` and the `Retry-After` header

When `PUT <crates-io-api>/crates/new` answers with HTTP `429 Too Many Requests`, `verctl` SHALL read the `Retry-After` HTTP header directly (supporting both IMF-fixdate and integer delta seconds) to drive `release bootstrap` waiting and bucket sync.
`verctl` SHALL NOT depend on parsing `cargo publish` stderr prose to detect `429` or extract retry times for stock crates.io uploads.

#### Scenario: 429 with `Retry-After` header

- **WHEN** `PUT <crates-io-api>/crates/new` returns HTTP `429` with `Retry-After: Wed, 02 Dec 2026 15:49:31 GMT`
- **THEN** `verctl` extracts the retry instant directly from the `Retry-After` header
- **AND** `release bootstrap` trusts created crates, syncs its local bucket to that instant, waits, and retries without re-packaging the crate

### Requirement: Cargo `NewCrate` metadata parity is verified in CI

The integration test suite SHALL run the workspace's pinned `cargo publish` against a local mock registry on a multi-feature fixture crate and compare the captured `NewCrate` JSON against the `NewCrate` JSON `verctl-registry` constructs from `cargo package`'s `.crate` archive.

#### Scenario: Toolchain bump changes Cargo's `NewCrate` schema

- **WHEN** `verctl` CI runs the parity test with the pinned Cargo toolchain
- **THEN** `verctl-registry`'s `NewCrate` JSON equals the JSON real `cargo publish` transmits field-for-field
