# release-bootstrap Specification

## Purpose

How `verctl release bootstrap` combines `release --new` and `release trust` for first-time crate publishing.

## Requirements

### Requirement: `release bootstrap` is `release --new` then `release trust`

`verctl release bootstrap [CRATE]...` SHALL run the `release --new` code path, then the `release trust` code path for each crate that run created.
It SHALL take every option `verctl release` takes.

#### Scenario: A new crate

- **WHEN** crates.io lacks `shrub-process` and `verctl release bootstrap` runs with both tokens
- **THEN** it releases with `--new`, creates `shrub-process`, and adds its trusted publisher entry
- **AND** it adds no entry to a crate it did not create

### Requirement: `release bootstrap` creates only the crates it names

With crate names, only those crates SHALL be creatable, and another crate crates.io lacks SHALL fail the release proof as it does without `--new`.
Several crates MAY be named, and an unknown name SHALL fail before any request, listing the known crate names.

#### Scenario: Two named crates

- **WHEN** crates.io lacks `demo-core` and `demo-cli` and `verctl release bootstrap demo-core demo-cli` runs
- **THEN** one release creates both, and each gets its entry

#### Scenario: Another crate the registry lacks

- **WHEN** crates.io lacks `demo-core` and `demo-cli` and `verctl release bootstrap demo-cli` runs
- **THEN** the release proof fails naming `demo-core`, and nothing is uploaded

#### Scenario: An unknown name

- **WHEN** `verctl release bootstrap nosuch` runs
- **THEN** it exits non-zero before any request, names `nosuch`, and lists the crates the repository uploads

### Requirement: `release bootstrap` needs both tokens

A real run SHALL need `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN`, both checked before any write, each missing one named, so no crate is created without its entry.
`--dry-run` SHALL need neither, SHALL need `GITHUB_TOKEN` for the reads a release makes, and SHALL print what both steps would do.

#### Scenario: No token

- **WHEN** `VERCTL_OWNER_TOKEN` is unset and `verctl release bootstrap` runs
- **THEN** it exits non-zero, names `VERCTL_OWNER_TOKEN`, and writes nothing

#### Scenario: A dry run

- **WHEN** neither crates.io token is set, `GITHUB_TOKEN` is set, crates.io lacks `demo`, and `verctl release bootstrap --dry-run` runs
- **THEN** it prints the release it would make and the entry it would add for `demo`, and exits zero

### Requirement: `release bootstrap` paces new crates proactively and trusts each batch

`verctl release bootstrap` SHALL track crates.io's `PublishNew` burst (5 crates, 10-minute refill) and `PublishUpdate` burst (30 crates, 1-minute refill) locally.
Before starting a crate upload whose bucket is empty, `release bootstrap` SHALL register trusted publishing for every crate created so far, wait until the next refill slot opens, and upload once without hitting `429 Too Many Requests`.
Existing crate updates SHALL use the `PublishUpdate` bucket and SHALL NOT wait behind `PublishNew`.

#### Scenario: Six new crates in one bootstrap run

- **WHEN** `verctl release bootstrap` creates five new crates in one burst and then prepares a sixth new crate
- **THEN** it registers trusted publishing for the first five crates before invoking `cargo publish` on the sixth
- **AND** waits until the first refill slot opens so the sixth crate uploads once without hitting `429`

### Requirement: `release bootstrap` syncs and resumes on pre-spent `429` responses

When a crate upload during `verctl release bootstrap` still receives `429 Too Many Requests` (for example from tokens spent before the run started), `release bootstrap` SHALL register trusted publishing for every crate created so far and sync its local bucket to the parsed retry time.
When that retry time is within 30 minutes, `release bootstrap` SHALL wait until it passes and retry the upload.
Plain `verctl release` SHALL remain fail-fast on `429 Too Many Requests`.

#### Scenario: Pre-spent burst hits 429 after creating a crate

- **WHEN** `verctl release bootstrap` creates `demo-core`, then `demo-cli` receives `429 Too Many Requests` with `Please try again after <GMT> and see https://crates.io/docs/rate-limits for more details.`, and succeeds on retry
- **THEN** `release bootstrap` registers trusted publishing for `demo-core` before retrying `demo-cli`
- **AND** retries `demo-cli` once the retry time passes, registers trusted publishing for `demo-cli`, and publishes the draft Release and tag

### Requirement: `release bootstrap` trusts created crates before any fatal upload stop

When any upload fails fatally during `verctl release bootstrap` after earlier crates were created in the same run, `release bootstrap` SHALL still register trusted publishing for the crates created before exiting non-zero.

#### Scenario: Fatal upload failure after creating a crate

- **WHEN** `verctl release bootstrap` creates `demo-core` and then `demo-cli` fails with a non-retryable error
- **THEN** `release bootstrap` still registers trusted publishing for `demo-core` before exiting non-zero
- **AND** leaves the Release as a draft with no tag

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
