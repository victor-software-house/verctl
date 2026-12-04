# publish-new Specification

## Purpose

How a repository opts in to creating new crates from CI through the reusable release workflow.

## Requirements

### Requirement: A repository may opt in to a token for new crates in CI

The reusable `release.yml` SHALL declare a boolean input `publish-new` defaulting to `false`, beside `publish` and `assets`.
With `publish-new: true` and the `registry-token` secret set, the release job SHALL run `verctl release --new`, which creates each package the registry lacks with that token.
Trusted publishing SHALL stay the default.

#### Scenario: The default

- **WHEN** a caller passes no `publish-new` input and crates.io lacks `demo`
- **THEN** the workflow publishes no token upload, and `verctl check registry` reports `demo` as missing

#### Scenario: The opt-in

- **WHEN** a caller passes `publish-new: true` with the `registry-token` secret and crates.io lacks `demo`
- **THEN** the release proof passes `demo` with a notice that the run creates it, and the release run publishes `demo` with that token

#### Scenario: The opt-in without a secret

- **WHEN** a caller passes `publish-new: true` and no `registry-token` secret
- **THEN** the workflow fails before any upload and names `registry-token`

### Requirement: The opt-in combines with trusted publishing

`crates-io-trusted-publishing` and `publish-new` SHALL combine, and the release proof's `registry` check SHALL count a missing crate as one the run can create.

#### Scenario: Both inputs

- **WHEN** a caller passes both inputs with the `registry-token` secret, crates.io lacks `demo-cli`, and lists `demo-core` without this version
- **THEN** the release uploads `demo-cli` with the registry token and `demo-core` with the trusted-publishing token

### Requirement: A release run plans a new standalone package

The run SHALL plan each crates.io package at `0.0.0` (standalone or Cargo workspace) when every upload targets crates.io and no crate exists on crates.io without `0.0.0`.
The package SHALL join when a crate is already listed at `0.0.0` or when `--new` allows a missing crate.
Publishing its draft Release SHALL create the tag, and `0.0.0` releases SHALL NOT require declared binary assets or a packslip bundle.
The plan job SHALL read the same `--new` input as the publish job.

#### Scenario: A new package inside a release run

- **WHEN** the release job runs with `publish-new: true`, standalone package `demo` at `0.0.0` is missing from crates.io, and the next registry upload of the run fails
- **THEN** `demo` `0.0.0` is on crates.io and in the run's plan, no tag `v0.0.0` exists, and the run's draft Release stays a draft until a rerun publishes it with tag `v0.0.0`

#### Scenario: Bootstrapping a Cargo workspace at `0.0.0` with declared assets

- **WHEN** `.ctl/ver.yaml` declares a Cargo workspace package `demo` at `0.0.0` with members `demo-core` and `demo-cli` and `assets` targets, neither crate exists on crates.io, and `verctl release bootstrap` runs with `VERCTL_REGISTRY_TOKEN`, `VERCTL_OWNER_TOKEN`, and `GITHUB_TOKEN`
- **THEN** `verctl` publishes `demo-core` and `demo-cli` at `0.0.0`, registers trusted publishing and `trustpub_only = true` for both, and publishes tag `v0.0.0` without requiring binary tarballs or `--skip-assets`

#### Scenario: An unbootstrapped `0.0.0` workspace stays out without `--new`

- **WHEN** `.ctl/ver.yaml` declares a Cargo workspace package `demo` at `0.0.0` whose members are absent from crates.io, and plain `verctl release` runs without `--new`
- **THEN** `verctl` reports `nothing to release` and writes nothing to crates.io or GitHub
