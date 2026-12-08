# release-gate Specification

## Purpose

The release gate prevents merges on the default branch while an existing version has an incomplete release, and reports its enforcement level in `status`.

## Requirements

### Requirement: The release gate blocks merges during an incomplete default-branch release

While the default branch has a version whose release is incomplete, `verctl check registry` SHALL fail on pull requests and merge groups, naming each pending release.
It SHALL first wait up to `--release-wait` (`VERCTL_RELEASE_WAIT`, default 1800s) for an active release workflow run at the default branch's tip.

#### Scenario: Pull request blocked by an incomplete release

- **WHEN** `main` has `demo` `0.4.0`, crates.io lacks it, no release run is active, and `verctl check registry` runs on a pull request
- **THEN** it exits non-zero, names `demo@0.4.0`, and `--format json` serializes `"gate": {"state": "blocked", "pending": [...]}`

#### Scenario: Pull request passes after an active release finishes

- **WHEN** a `release.yml` run at `main`'s tip is active and completes with `demo@0.4.0` published before `--release-wait` expires
- **THEN** `verctl check registry` exits zero with `"gate": {"state": "open"}`

#### Scenario: Wait timeout expires

- **WHEN** the active release run at `main`'s tip outlasts `--release-wait`
- **THEN** `verctl check registry` exits non-zero naming the run URL and timeout

### Requirement: Flat six-variant gate JSON representation

`verctl check registry --format json` SHALL serialize the gate under `"gate"` with `"state"` set to one of `open`, `blocked`, `advisory`, `repairing`, `bypassed`, or `unavailable`, with no `stance` field and no `held` state.

#### Scenario: Local advisory run with a pending release

- **WHEN** `verctl check registry --format json` runs outside Actions while `demo@0.4.0` is incomplete on `main`
- **THEN** it exits zero and serializes `"gate": {"state": "advisory", "pending": [{"name": "demo", "version": "0.4.0"}]}`

### Requirement: The `verctl: bypass-gate` label bypasses only the release gate

A pull request or merge group carrying the label `verctl: bypass-gate` SHALL pass the release gate with `"gate": {"state": "bypassed", "pending": [...]}` and a notice.
Every other `registry` proof SHALL still fail on error.

#### Scenario: Bypass label passes gate but not owner proof

- **WHEN** a pull request labelled `verctl: bypass-gate` runs `verctl check registry` and `demo` lacks an expected owner
- **THEN** the gate reports `bypassed` as a notice and the check exits non-zero naming the missing owner

### Requirement: `status` reports gate enforcement

`verctl status` SHALL read the default branch's rules and report enforcement as `merge-queue`, `rulesets-without-queue`, `neither`, or `unknown` (with `reason`) under `"enforcement"` in JSON.

#### Scenario: Default branch has a merge queue

- **WHEN** the default branch rules include `required_status_checks` and `merge_queue` and `verctl status --format json` runs
- **THEN** JSON includes `"enforcement": {"state": "merge-queue"}`

### Requirement: Gate label checks read pull request labels live from the GitHub API

On `pull_request`, `pull_request_target`, and `merge_group` events, `verctl check registry` SHALL resolve the pull request number through the shared event payload reader and fetch current labels from the GitHub API.
It SHALL ignore stale labels from the webhook payload file.

#### Scenario: Release-plumbing repair PR passes the gate using live API labels

- **WHEN** `demo@0.4.0` is incomplete on `main`, `GITHUB_EVENT_PATH` lists no labels, the GitHub API lists `verctl: repair-release`, the PR changes only `mise.toml`, and `verctl check registry --format json` runs
- **THEN** it exits zero and serializes `"gate": {"state": "repairing", "pending": [{"name": "demo", "version": "0.4.0"}]}`

### Requirement: The `verctl: repair-release` label admits release-plumbing repair pull requests

A pull request or merge group carrying `verctl: repair-release` SHALL pass the release gate with `"gate": {"state": "repairing", "pending": [...]}` when every changed file is release/CI plumbing.
Missing default-branch crates awaiting bootstrap SHALL downgrade to `new` with a repair notice.
All other `registry` proofs and non-plumbing path checks SHALL still fail on error.

#### Scenario: Repair PR passes while a default-branch crate awaits first-publish bootstrap

- **WHEN** `demo@0.0.0` is incomplete on `main` and missing from crates.io, a PR labelled `verctl: repair-release` changes only `mise.release.toml`, and `verctl check registry --format json` runs
- **THEN** it exits zero, serializes `"gate": {"state": "repairing", "pending": [{"name": "demo", "version": "0.0.0"}]}`, and reports `demo` with `"state": "new"` and `"origin": "default-branch"`

#### Scenario: Repair label refused on package source changes

- **WHEN** `demo@0.4.0` is incomplete on `main`, a pull request labelled `verctl: repair-release` modifies `src/lib.rs`, and `verctl check registry` runs
- **THEN** it exits non-zero and names `src/lib.rs` as disallowed under `verctl: repair-release`

#### Scenario: Repair label passes gate but not owner proof

- **WHEN** a pull request labelled `verctl: repair-release` changes only `mise.toml` while `demo` lacks an expected owner on crates.io
- **THEN** `verctl check registry` exits non-zero naming the missing owner
