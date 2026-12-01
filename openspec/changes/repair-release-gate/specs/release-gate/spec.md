## MODIFIED Requirements

### Requirement: Flat five-variant gate JSON representation

`verctl check registry --format json` SHALL serialize the gate under `"gate"` with `"state"` set to one of `open`, `blocked`, `advisory`, `repairing`, `bypassed`, or `unavailable`, with no `stance` field and no `held` state.

#### Scenario: Local advisory run with a pending release

- **WHEN** `verctl check registry --format json` runs outside Actions while `demo@0.4.0` is incomplete on `main`
- **THEN** it exits zero and serializes `"gate": {"state": "advisory", "pending": [{"name": "demo", "version": "0.4.0"}]}`

## ADDED Requirements

### Requirement: The `verctl: repair-release` label admits release-plumbing repair pull requests

A pull request or merge group carrying `verctl: repair-release` SHALL pass the release gate with `"gate": {"state": "repairing", "pending": [...]}` and a notice when every changed file since the default-branch merge-base is release/CI plumbing.
No fragment, package manifest, changelog, lockfile, or source file may change.
Every other `registry` proof SHALL still fail on error.
When any changed file is outside release/CI plumbing, `verctl check registry` SHALL fail naming each disallowed path.

#### Scenario: Release-plumbing repair PR passes the gate

- **WHEN** `demo@0.4.0` is incomplete on `main`, a pull request labelled `verctl: repair-release` changes only `mise.toml`, and `verctl check registry --format json` runs
- **THEN** it exits zero and serializes `"gate": {"state": "repairing", "pending": [{"name": "demo", "version": "0.4.0"}]}`

#### Scenario: Repair label refused on package source changes

- **WHEN** `demo@0.4.0` is incomplete on `main`, a pull request labelled `verctl: repair-release` modifies `src/lib.rs`, and `verctl check registry` runs
- **THEN** it exits non-zero and names `src/lib.rs` as disallowed under `verctl: repair-release`

#### Scenario: Repair label passes gate but not owner proof

- **WHEN** a pull request labelled `verctl: repair-release` changes only `mise.toml` while `demo` lacks an expected owner on crates.io
- **THEN** `verctl check registry` exits non-zero naming the missing owner
