## MODIFIED Requirements

### Requirement: A patch release is checked for API breaks

`verctl semver` SHALL build rustdoc JSON for both the current tree and the
baseline release git tag (from `tags.template`), using `--locked` whenever
`Cargo.lock` exists and never setting `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`.
It SHALL then run `cargo semver-checks --current-rustdoc <current> --baseline-rustdoc <baseline> --package <crate> --release-type minor`
for each eligible 0.x patch crate, failing with every crate that breaks.

#### Scenario: A break on a 0.0.z crate

- **WHEN** `demo` is at 0.0.2 on crates.io and tagged `v0.0.2`, `.changeset/` contains only `demo: patch`, and the change removes a public function
- **THEN** `verctl semver` builds locked rustdoc JSON for `HEAD` and `v0.0.2`, runs `cargo semver-checks --current-rustdoc <current> --baseline-rustdoc <baseline> --package demo --release-type minor`
- **AND** exits non-zero naming `demo@0.0.2`

#### Scenario: An addition on a 0.y.z crate

- **WHEN** `demo` is at 0.4.10 on crates.io and tagged `v0.4.10`, and a public function was added
- **THEN** `verctl semver` reports `demo` as `passed`

#### Scenario: Fresh baseline under publish-age cooldown needs no retry

- **WHEN** `CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE` is set to `3 days`, `CARGO_TRUSTED_OWNERS` is unset, `demo` `0.9.0` was published 1 hour ago, and `Cargo.lock` locks all dependencies at both `HEAD` and `v0.9.0`
- **THEN** `verctl semver` succeeds in one pass with no cooldown rejection and no retry

## ADDED Requirements

### Requirement: Baseline release tags are fetched on demand

When a baseline release tag is absent locally and the repository has an
`origin` remote, `verctl semver` SHALL fetch that tag from `origin` without
converting a full clone into a shallow clone.
When the tag exists neither locally nor on `origin`, `verctl semver` SHALL fail
naming the missing tag.

#### Scenario: Shallow checkout fetches missing baseline tag

- **WHEN** a shallow checkout lacks `refs/tags/v0.9.0` locally and `origin` serves `v0.9.0`
- **THEN** `verctl semver` fetches `refs/tags/v0.9.0`, extracts its tree, and completes the check

#### Scenario: Missing baseline tag fails clearly

- **WHEN** `v0.9.0` exists neither locally nor on `origin`
- **THEN** `verctl semver` exits non-zero and names `v0.9.0`

## REMOVED Requirements

### Requirement: A check blocked only by trusted crates runs a second time

**Reason**: Locked rustdoc JSON generation against the baseline git tag's `Cargo.lock` never invokes unlocked dependency resolution against crates.io, so cooldown retries and `CARGO_TRUSTED_OWNERS` lookups are obsolete.
**Migration**: Remove `CARGO_TRUSTED_OWNERS` handling from `verctl semver`; repositories continue keeping `Cargo.lock` committed.

### Requirement: A check blocked by an untrusted crate fails as before

**Reason**: Replaced by deterministic locked rustdoc builds that never disable `min-publish-age`.
**Migration**: No action required by repositories.
