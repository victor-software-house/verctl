# release-checks Specification

## Purpose

How `verctl check` runs named checks and reports each result.

## Requirements

### Requirement: `check` runs the checks it names

`verctl check [CHECK]...` SHALL run each named check, from `fragments`, `served`, `versions`, `registry` and `trust`, and SHALL report each one's result.
Names SHALL add up and never overlap, and each check SHALL run once however often its name appears.

With no name, `check` SHALL run `fragments` and `served`.
These need only the checkout, with no network and no token.
`--all` (`-a`) SHALL run every check.
An unknown name SHALL fail the parse and list the known names.

#### Scenario: Bare check

- **WHEN** `verctl check` runs with no name and no network
- **THEN** it runs `fragments` and `served`, sends no request, and exits zero when both pass

#### Scenario: Two names

- **WHEN** `verctl check versions registry` runs in CI
- **THEN** it runs `versions` and `registry` only, and reports each one's result

#### Scenario: Every check

- **WHEN** `verctl check --all` runs with no owner's token in `VERCTL_OWNER_TOKEN`
- **THEN** it runs all five checks, and `trust` fails naming `VERCTL_OWNER_TOKEN`

#### Scenario: An unknown name

- **WHEN** `verctl check release` runs
- **THEN** it exits 2 and lists `fragments`, `served`, `versions`, `registry` and `trust`

### Requirement: `check` takes no `--versions` flag

`verctl check` SHALL NOT accept `--versions`, and SHALL NOT read `VERCTL_VERSIONS`.
The comparison of manifests with the default branch SHALL run only as the `versions` check.

#### Scenario: The removed flag

- **WHEN** `verctl check --versions` runs
- **THEN** it exits 2 with clap's unknown-argument error, and runs no check

### Requirement: The `registry` check proves the registry side without a token

`verctl check registry` SHALL prove, for each crate the repository publishes to crates.io, that the crate exists, and that its owners include every login its `owners` lists.
Without any `owners` for a crate it SHALL skip the owner proof for that crate and say so.

It SHALL report, as evidence and not as proof, whether the crate's latest version came through trusted publishing from the repository.
It SHALL exit non-zero naming each crate and each failed proof.

#### Scenario: Every crate is ready

- **WHEN** `.ctl/ver.yaml` sets `owners: [any-victor]`, each crate exists and lists `any-victor` as an owner, and `verctl check registry` runs with no token
- **THEN** it exits zero, and reports for each crate whether its latest version came through trusted publishing from the repository

#### Scenario: An owner is missing

- **WHEN** `.ctl/ver.yaml` sets `owners: [any-victor]` and crate `demo` lists only `alice` as an owner
- **THEN** `verctl check registry` exits non-zero, names `demo`, the missing login `any-victor`, and the owners it found

### Requirement: The `registry` check repeats every request on a rerun

The `registry` check SHALL need the network and no token.
A rerun SHALL repeat every request whatever the state of the pull request.

#### Scenario: A rerun repeats the proof

- **WHEN** `verctl check registry` failed on `demo-extra`, which the default branch has, the operator ran `verctl release bootstrap demo-extra` at the default branch's tip, and the CI job reruns with "Re-run failed jobs"
- **THEN** the rerun queries crates.io again and exits zero

### Requirement: The `trust` check proves the trusted publisher with an owner's token

`verctl check trust` SHALL read `VERCTL_OWNER_TOKEN`, an owner's token with the `trusted-publishing` scope, and SHALL prove for each crate that a trusted publisher entry names the repository and the workflow file `release_workflow` names.
Without the token it SHALL fail and name the variable.

#### Scenario: A missing entry

- **WHEN** `VERCTL_OWNER_TOKEN` contains an owner's token, and crate `demo` has no trusted publisher entry naming `release.yml`
- **THEN** `verctl check trust` exits non-zero and names `demo` as lacking a trusted publisher for `release.yml`

#### Scenario: No token

- **WHEN** `VERCTL_OWNER_TOKEN` is unset and `verctl check trust` runs
- **THEN** it exits non-zero, names `VERCTL_OWNER_TOKEN`, and sends no request to `/api/v1/trusted_publishing/github_configs`

### Requirement: Registry and trust rows carry a typed `origin` field

Each row in `verctl check registry --format json` and `verctl check trust --format json` SHALL serialize `"origin"` as `default-branch`, `post-tag-member`, or `pull-request`, and SHALL NOT serialize a `"held"` boolean.

#### Scenario: Post-tag workspace member reports `post-tag-member` origin

- **WHEN** a workspace member crate `demo-extra` was added to `main` after tag `v0.1.0`, the gate is `open`, and `verctl check registry --format json` runs
- **THEN** the row for `demo-extra` serializes `"origin": "post-tag-member"` and `"state": "new"`, with no `"held"` key

#### Scenario: Crate added in a pull request reports `pull-request` origin

- **WHEN** crate `demo-new` exists only on the pull request branch and `verctl check registry --format json` runs
- **THEN** the row for `demo-new` serializes `"origin": "pull-request"` and `"state": "new"`, with no `"held"` key

### Requirement: `check registry` and `check trust` enforce `trustpub_only` by default

For every crates.io crate that exists on crates.io and whose package has `trusted_publishing_only` enabled, `verctl check registry` and `verctl check trust` SHALL read `crate.trustpub_only` from `GET /api/v1/crates/{name}?include=` and fail when `crate.trustpub_only` is `false`, naming `verctl release trust <crate>` and `trusted_publishing_only = false`.
Opting out with `trusted_publishing_only = false` SHALL pass without error.

#### Scenario: Existing crate allows API-token publishing under default config

- **WHEN** `demo` exists on crates.io with `trustpub_only: false` and `versions`, `keywords`, and `categories` set to `null`, and `.config/ver.toml` omits `trusted_publishing_only`
- **THEN** `verctl check registry` requests `GET /api/v1/crates/demo?include=` and fails naming `demo`, `verctl release trust demo`, and `trusted_publishing_only = false`
- **AND** `verctl check trust` fails with the same fix even when the GitHub trusted publisher entry is present

#### Scenario: Package opts out of `trusted_publishing_only`

- **WHEN** `demo` exists on crates.io with `trustpub_only: false` and `.config/ver.toml` sets `trusted_publishing_only = false`
- **THEN** `verctl check registry` and `verctl check trust` pass
