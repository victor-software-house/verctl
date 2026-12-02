## ADDED Requirements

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
