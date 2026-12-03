# `cargo-new-crate-parity` Specification

## Purpose

Offline contract testing that proves `verctl-registry` constructs the exact `crates_io::NewCrate` JSON payload transmitted by the repository's pinned `cargo publish`.

## Requirements

### Requirement: Cargo `NewCrate` metadata parity is verified offline in CI

The integration test suite SHALL run the workspace's pinned `cargo publish --no-verify` against a local mock sparse registry on a multi-feature fixture crate and assert field-for-field JSON equality between Cargo's transmitted `NewCrate` payload and `verctl_registry::publish::read_new_crate`.

#### Scenario: Pinned Cargo toolchain matches `verctl-registry` field-for-field

- **WHEN** `verify:test` runs the parity test with the pinned Cargo toolchain
- **THEN** the `NewCrate` JSON built by `verctl-registry` from `cargo package`'s `.crate` archive equals the `NewCrate` JSON transmitted by `cargo publish` across every package, feature, badge, README, and dependency field
