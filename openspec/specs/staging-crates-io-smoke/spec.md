# `staging-crates-io-smoke` Specification

## Purpose

Live end-to-end smoke verification of `verctl` publishing, sparse-index lookup, and trusted-publishing configuration against `staging.crates.io`.

## Requirements

### Requirement: Live `staging.crates.io` smoke workflow verifies end-to-end wire compatibility

The repository SHALL provide a `workflow_dispatch` smoke workflow that exercises `verctl` direct publishing, sparse-index verification, and trusted-publishing registration against `https://staging.crates.io/api/v1` and `https://index.staging.crates.io` using an isolated staging token.

#### Scenario: Pre-release smoke check against `staging.crates.io`

- **WHEN** an operator dispatches `staging-smoke.yml` with `STAGING_CRATES_IO_TOKEN` configured
- **THEN** `verctl` packages a fixture crate, publishes it to `staging.crates.io`, confirms listing on `index.staging.crates.io`, and verifies trusted-publishing registration end-to-end
