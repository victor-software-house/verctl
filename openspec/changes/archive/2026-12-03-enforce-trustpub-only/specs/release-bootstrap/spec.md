## ADDED Requirements

### Requirement: `release trust` and `release bootstrap` enable `trustpub_only` by default

When `trusted_publishing_only` is enabled for a crate and
`--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) is unset,
`verctl release trust` and `verctl release bootstrap` SHALL call
`PATCH /api/v1/crates/{name}` with `{"crate": {"trustpub_only": true}}` only
after confirming the crate's GitHub trusted publisher entry is present.
During `release bootstrap`, only newly created crates SHALL be touched.

#### Scenario: `release trust` upgrades an existing trusted crate

- **WHEN** `demo` already lists this repository's GitHub trusted publisher entry with `trustpub_only: false` and `verctl release trust demo` runs
- **THEN** `verctl` sends `PATCH /api/v1/crates/demo` with `{"crate": {"trustpub_only": true}}` and reports `enforced`

#### Scenario: `--allow-token-publish` skips setting `trustpub_only`

- **WHEN** `verctl release trust demo --allow-token-publish` runs on a crate with `trustpub_only: false`
- **THEN** `verctl` ensures the GitHub trusted publisher entry and sends no `PATCH /api/v1/crates/demo`

#### Scenario: Bootstrapping a new member in a workspace with existing `trustpub_only` crates

- **WHEN** `demo-core` already exists on crates.io with `trustpub_only: true` and `demo-cli` is missing, and `verctl release bootstrap` runs
- **THEN** `verctl` publishes, trusts, and sets `trustpub_only = true` only on `demo-cli` and sends no upload or patch for `demo-core`
