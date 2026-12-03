## ADDED Requirements

### Requirement: `check registry` and `check trust` enforce `trustpub_only` by default

For every crates.io crate that exists on crates.io and whose package has
`trusted_publishing_only` enabled (the default in `.ctl/ver.yaml`),
`verctl check registry` and `verctl check trust` SHALL read
`GET /api/v1/crates/{name}` and fail when `crate.trustpub_only` is `false`,
naming `verctl release trust <crate>` and `trusted_publishing_only: false`.
Opting out with `trusted_publishing_only: false` SHALL pass without error.

#### Scenario: Existing crate allows API-token publishing under default config

- **WHEN** `demo` exists on crates.io with `trustpub_only: false` and `.ctl/ver.yaml` omits `trusted_publishing_only`
- **THEN** `verctl check registry` fails naming `demo`, `verctl release trust demo`, and `trusted_publishing_only: false`
- **AND** `verctl check trust` fails with the same fix even when the GitHub trusted publisher entry is present

#### Scenario: Package opts out of `trusted_publishing_only`

- **WHEN** `demo` exists on crates.io with `trustpub_only: false` and `.ctl/ver.yaml` sets `trusted_publishing_only: false`
- **THEN** `verctl check registry` and `verctl check trust` pass
