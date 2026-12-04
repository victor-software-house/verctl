## MODIFIED Requirements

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
