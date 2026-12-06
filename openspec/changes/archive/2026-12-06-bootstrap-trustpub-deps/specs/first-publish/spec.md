## MODIFIED Requirements

### Requirement: `release --stage-missing` stages the mutable draft Release when crates await bootstrap

With `--stage-missing` (`VERCTL_STAGE_MISSING`) and no `--new`, when only crates missing from crates.io fail the release proof, `verctl release` SHALL stage the mutable draft Release at `HEAD`, upload missing declared assets, create no tag, report `awaiting-bootstrap`, and exit zero.
Without `VERCTL_TRUSTED_PUBLISHING_TOKEN` (or with `--releases-only`), it SHALL publish no crates.
Any other proof failure SHALL still exit non-zero and write nothing.

#### Scenario: Missing crates with assets staged in draft

- **WHEN** `demo-core` is missing from crates.io, `VERCTL_TRUSTED_PUBLISHING_TOKEN` is unset, every other release proof passes, and `verctl release --stage-missing --assets-dir <dir>` runs
- **THEN** it creates or reuses the draft Release at `HEAD`, uploads the declared assets to that draft, publishes no crate, creates no tag, reports `awaiting-bootstrap` naming `demo-core`, and exits zero

#### Scenario: Another proof failure still fails hard

- **WHEN** `demo-core` is missing from crates.io and `demo` lacks a declared owner on crates.io, and `verctl release --stage-missing` runs
- **THEN** it exits non-zero and writes no draft Release

## ADDED Requirements

### Requirement: `release --stage-missing` publishes eligible OIDC prerequisites before awaiting bootstrap

When `--stage-missing` runs with `VERCTL_TRUSTED_PUBLISHING_TOKEN` set and `--releases-only` unset, `verctl release` SHALL publish every eligible existing crates.io crate that does not transitively depend on a missing or skipped crate via OIDC before returning `awaiting-bootstrap`.
It SHALL skip missing crates, their transitive dependents, and non-crates.io packages, and SHALL keep the draft Release unpublished with no tag.

#### Scenario: Existing `trustpub_only` prerequisite publishes via OIDC before bootstrap

- **WHEN** workspace member `demo-core` already exists on crates.io with `trustpub_only: true`, new member `demo-cli` depends on `demo-core` at `0.7.0` and is missing from crates.io, `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set, and `verctl release --stage-missing` runs
- **THEN** it opens or reuses the draft Release at `HEAD`, uploads `demo-core` `0.7.0` using `VERCTL_TRUSTED_PUBLISHING_TOKEN`, skips `demo-cli`, creates no tag, reports `awaiting-bootstrap` with `demo-core` in `packages` and `demo-cli` in `awaiting_bootstrap`, and exits zero
- **AND** a subsequent local `verctl release bootstrap` sees `demo-core` `0.7.0` already listed, publishes and trusts `demo-cli`, enforces `trustpub_only = true` on `demo-cli`, and finalizes the draft Release into tag `v0.7.0`

#### Scenario: Existing crate depending on a missing crate stays skipped during staging

- **WHEN** workspace member `demo-core` exists on crates.io, `demo-mid` depends on `demo-core` and is missing from crates.io, `demo-top` exists on crates.io and depends on `demo-mid`, `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set, and `verctl release --stage-missing` runs
- **THEN** it uploads only `demo-core` via OIDC, skips both `demo-mid` and `demo-top`, leaves the draft Release unpublished with no tag, and reports `awaiting-bootstrap` naming `demo-mid`
