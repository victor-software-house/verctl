# versioning Specification

## Purpose

Which bumps verctl applies to a package's version: what a fragment may move, what `prepare` and `check` refuse, and the per-package keys that change that.

## Requirements

### Requirement: A new package releases 0.0.1 first

verctl SHALL refuse a `minor` or `major` bump on a package whose current version
is `0.0.0`, with or without a pre-release or build suffix.
A package that declares `first_minor: true` is the one exception.
The refusal SHALL name the package and the `first_minor` key.

#### Scenario: A patch fragment on a new package

- **WHEN** `Cargo.toml` declares version `0.0.0` for package `demo` and `.changeset/first.md` contains `demo: patch`
- **THEN** `verctl prepare --dry-run` plans `demo` from `0.0.0` to `0.0.1`

#### Scenario: A minor fragment on a new package

- **WHEN** `Cargo.toml` declares version `0.0.0` for package `demo` and `.changeset/first.md` contains `demo: minor`
- **THEN** `verctl prepare --dry-run` exits non-zero
- **AND** its error names `package demo` and `first_minor`

#### Scenario: The operator opens a package at 0.1.0

- **WHEN** package `demo` at `0.0.0` declares `first_minor: true` in `.ctl/ver.yaml` and `.changeset/first.md` contains `demo: minor`
- **THEN** `verctl prepare --dry-run` plans `demo` from `0.0.0` to `0.1.0`

#### Scenario: A none fragment on a new package

- **WHEN** package `demo` at `0.0.0` has only `.changeset/first.md` containing `demo: none`
- **THEN** `verctl prepare --dry-run` plans no bump and exits zero

### Requirement: check refuses what prepare refuses

`verctl check` SHALL plan the pending fragments against `.ctl/ver.yaml` and the
manifests it names when any fragment is pending, and SHALL fail on any bump
`prepare` would refuse.

#### Scenario: A package with no pending fragments

- **WHEN** `.changeset/` contains no fragments and no `.ctl/ver.yaml` exists
- **THEN** `verctl check` exits zero without reading the declarations

#### Scenario: A minor fragment on a new package fails check

- **WHEN** package `demo` at `0.0.0` has `.changeset/first.md` containing `demo: minor`
- **THEN** `verctl check` exits non-zero and its error names `first_minor`

#### Scenario: A patch fragment on a new package passes check

- **WHEN** package `demo` at `0.0.0` has `.changeset/first.md` containing `demo: patch`
- **THEN** `verctl check` exits zero
