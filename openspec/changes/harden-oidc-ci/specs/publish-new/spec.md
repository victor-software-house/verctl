## REMOVED Requirements

### Requirement: A repository may opt in to a token for new crates in CI

**Reason**: Creating new crates on crates.io from CI required storing a long-lived static API token in GitHub Actions secrets. New crates are created only through local `verctl release bootstrap` or `verctl release --new`, while CI stages missing crates into a mutable draft Release via `VERCTL_STAGE_MISSING`.
**Migration**: Remove `publish-new` and `secrets.registry-token` from crates.io callers of `release.yml`, let CI stage missing crates into the draft Release, and run `verctl release bootstrap` locally.

### Requirement: The opt-in combines with trusted publishing

**Reason**: `publish-new` is removed from `release.yml` and CI refuses static `VERCTL_REGISTRY_TOKEN` for crates.io uploads.
**Migration**: Run `verctl release bootstrap` locally to create missing crates and register trusted publishing, then let OIDC CI publish existing `trustpub_only` crates and finalize the draft Release.

## MODIFIED Requirements

### Requirement: A release run plans a new standalone package

The run SHALL plan each crates.io package at `0.0.0` (standalone or Cargo workspace) when every upload targets crates.io and no crate exists on crates.io without `0.0.0`.
The package SHALL join when a crate is already listed at `0.0.0` or when local `--new` allows a missing crate.
Publishing its draft Release SHALL create the tag, `0.0.0` releases SHALL NOT require binary assets or a packslip, and `release.yml` SHALL NOT pass `VERCTL_NEW`.

#### Scenario: A new package inside a release run

- **WHEN** local `verctl release --new` runs for standalone package `demo` at `0.0.0` missing from crates.io, and the next registry upload of the run fails
- **THEN** `demo` `0.0.0` is on crates.io and in the run's plan, no tag `v0.0.0` exists, and the run's draft Release stays a draft until a rerun publishes it with tag `v0.0.0`

#### Scenario: Bootstrapping a Cargo workspace at `0.0.0` with declared assets

- **WHEN** `.ctl/ver.yaml` declares a Cargo workspace package `demo` at `0.0.0` with members `demo-core` and `demo-cli` and `assets` targets, neither crate exists on crates.io, and local `verctl release bootstrap` runs with `VERCTL_REGISTRY_TOKEN`, `VERCTL_OWNER_TOKEN`, and `GITHUB_TOKEN`
- **THEN** `verctl` publishes `demo-core` and `demo-cli` at `0.0.0`, registers trusted publishing and `trustpub_only = true` for both, and publishes tag `v0.0.0` without requiring binary tarballs or `--skip-assets`

#### Scenario: An unbootstrapped `0.0.0` workspace stays out without `--new`

- **WHEN** `.ctl/ver.yaml` declares a Cargo workspace package `demo` at `0.0.0` whose members are absent from crates.io, and plain `verctl release` runs without `--new`
- **THEN** `verctl` reports `nothing to release` and writes nothing to crates.io or GitHub
