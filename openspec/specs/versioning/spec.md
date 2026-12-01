# versioning Specification

## Purpose

Which bumps verctl applies to a package's version: what a fragment may move, what `prepare` and `check` refuse, and the per-package keys that change that.

## Requirements

### Requirement: A new package releases 0.0.1 first

A new standalone package SHALL first publish at `0.0.0` through `verctl release --new`.
Its first Version PR release SHALL be `0.0.1`.

verctl SHALL refuse a `minor` or `major` bump on a package whose current version
is `0.0.0`, with or without a pre-release or build suffix.
A package that declares `first_minor: true` is the one exception.
The refusal SHALL name the package and the `first_minor` key.

#### Scenario: A patch fragment on a new package

- **WHEN** `Cargo.toml` declares version `0.0.0` for package `demo` and `.changeset/first.md` contains `demo: patch`
- **THEN** `verctl version --dry-run` plans `demo` from `0.0.0` to `0.0.1`

#### Scenario: A minor fragment on a new package

- **WHEN** `Cargo.toml` declares version `0.0.0` for package `demo` and `.changeset/first.md` contains `demo: minor`
- **THEN** `verctl version --dry-run` exits non-zero
- **AND** its error names `package demo` and `first_minor`

#### Scenario: The operator opens a package at 0.1.0

- **WHEN** package `demo` at `0.0.0` declares `first_minor: true` in `.ctl/ver.yaml` and `.changeset/first.md` contains `demo: minor`
- **THEN** `verctl version --dry-run` plans `demo` from `0.0.0` to `0.1.0`

#### Scenario: A none fragment on a new package

- **WHEN** package `demo` at `0.0.0` has only `.changeset/first.md` containing `demo: none`
- **THEN** `verctl version --dry-run` plans no bump and exits zero

#### Scenario: A new standalone package first publishes at 0.0.0

- **WHEN** package `demo` at `0.0.0` is absent from crates.io and `verctl release --new` runs
- **THEN** it publishes `demo` `0.0.0`
- **AND** the first Version PR for `demo`, with `.changeset/first.md` containing `demo: patch`, plans `0.0.0` to `0.0.1`

### Requirement: check refuses what version refuses

`verctl check` SHALL plan the pending fragments against `.ctl/ver.yaml` and the
manifests it names when any fragment is pending, and SHALL fail on any bump
`version` would refuse.

#### Scenario: A package with no pending fragments

- **WHEN** `.changeset/` contains no fragments and no `.ctl/ver.yaml` exists
- **THEN** `verctl check` exits zero without reading the declarations

#### Scenario: A minor fragment on a new package fails check

- **WHEN** package `demo` at `0.0.0` has `.changeset/first.md` containing `demo: minor`
- **THEN** `verctl check` exits non-zero and its error names `first_minor`

#### Scenario: A patch fragment on a new package passes check

- **WHEN** package `demo` at `0.0.0` has `.changeset/first.md` containing `demo: patch`
- **THEN** `verctl check` exits zero

### Requirement: check registry fails a never-published package that is not at 0.0.0

`verctl check registry` SHALL fail a standalone package that crates.io lacks and whose version is not `0.0.0`.
The rule lives in that check because only it reads crates.io.
A member of a shared-version group, a workspace member with `version.workspace = true`, SHALL first publish at the group's current version.
`check registry` SHALL NOT apply the `0.0.0` rule to it.

#### Scenario: A never-published package at another version

- **WHEN** standalone package `demo` is absent from crates.io and `Cargo.toml` declares version `0.2.0`
- **THEN** `verctl check registry` exits non-zero and its error names `demo`, `0.2.0`, and `0.0.0`

#### Scenario: A member of a shared-version group

- **WHEN** workspace member `demo-cli` sets `version.workspace = true`, the workspace version is `0.7.0`, and `demo-cli` is absent from crates.io
- **THEN** `verctl release --new` publishes `demo-cli` `0.7.0`
- **AND** `verctl check registry` does not apply the `0.0.0` rule to `demo-cli`
