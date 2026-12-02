## ADDED Requirements

### Requirement: `release bootstrap` waits through crates.io burst limits and trusts each batch

When an upload during `verctl release bootstrap` hits `429 Too Many Requests`, `release bootstrap` SHALL register trusted publishing for every crate created so far before waiting or stopping.
When the response carries a parseable `try again after` timestamp within 30 minutes, `release bootstrap` SHALL wait until that timestamp passes (plus a short buffer) and retry that upload.
Plain `verctl release` SHALL remain fail-fast on `429 Too Many Requests`.

#### Scenario: Burst limit hit after creating a crate

- **WHEN** `verctl release bootstrap` creates `demo-core`, then `demo-cli` receives `429 Too Many Requests` with `Please try again after <GMT> and see https://crates.io/docs/rate-limits for more details.`, and succeeds on retry
- **THEN** `release bootstrap` registers trusted publishing for `demo-core` before retrying `demo-cli`
- **AND** retries `demo-cli` once the retry time passes, registers trusted publishing for `demo-cli`, and publishes the draft Release and tag

### Requirement: `release bootstrap` trusts created crates before any fatal upload stop

When any upload fails fatally during `verctl release bootstrap` after earlier crates were created in the same run, `release bootstrap` SHALL still register trusted publishing for the crates created before exiting non-zero.

#### Scenario: Fatal upload failure after creating a crate

- **WHEN** `verctl release bootstrap` creates `demo-core` and then `demo-cli` fails with a non-retryable error
- **THEN** `release bootstrap` still registers trusted publishing for `demo-core` before exiting non-zero
- **AND** leaves the Release as a draft with no tag
