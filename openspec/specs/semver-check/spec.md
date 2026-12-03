# semver-check Specification

## Purpose

Which releases verctl checks for public API breaks, and which crates of a package it checks.

## Requirements

### Requirement: A patch release is checked for API breaks

`verctl semver` SHALL build rustdoc JSON for both the current tree and the
baseline release git tag (from `tags.template`), using `--locked` whenever
`Cargo.lock` exists and never setting `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`.
It SHALL then run `cargo semver-checks --current-rustdoc <current> --baseline-rustdoc <baseline> --package <crate> --release-type minor`
for each eligible 0.x patch crate, failing with every crate that breaks.

#### Scenario: A break on a 0.0.z crate

- **WHEN** `demo` is at 0.0.2 on crates.io and tagged `v0.0.2`, `.changeset/` contains only `demo: patch`, and the change removes a public function
- **THEN** `verctl semver` builds locked rustdoc JSON for `HEAD` and `v0.0.2`, runs `cargo semver-checks --current-rustdoc <current> --baseline-rustdoc <baseline> --package demo --release-type minor`
- **AND** exits non-zero naming `demo@0.0.2`

#### Scenario: An addition on a 0.y.z crate

- **WHEN** `demo` is at 0.4.10 on crates.io and tagged `v0.4.10`, and a public function was added
- **THEN** `verctl semver` reports `demo` as `passed`

#### Scenario: Fresh baseline under publish-age cooldown needs no retry

- **WHEN** `CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE` is set to `3 days`, `CARGO_TRUSTED_OWNERS` is unset, `demo` `0.9.0` was published 1 hour ago, and `Cargo.lock` locks all dependencies at both `HEAD` and `v0.9.0`
- **THEN** `verctl semver` succeeds in one pass with no cooldown rejection and no retry

### Requirement: A minor release skips the check

`verctl semver` SHALL skip a crate whose package has a pending `minor` or
`major` fragment, or whose manifest major.minor differs from its crates.io
baseline.

#### Scenario: A minor fragment

- **WHEN** `.changeset/break.md` names `demo: minor`
- **THEN** `verctl semver` reports `demo` as skipped and runs no check for it

#### Scenario: The Version PR

- **WHEN** the manifest shows 0.1.0 and crates.io's newest release is 0.0.2
- **THEN** `verctl semver` reports `demo` as skipped

### Requirement: Each crate of a workspace package is checked

`verctl semver` SHALL check each publishing member of a virtual workspace
package under its own crate name.
`verctl semver` SHALL skip a crate with no release on crates.io.

#### Scenario: A new member

- **WHEN** the package at a virtual `Cargo.toml` has members `demo-core` (0.0.2 on crates.io) and `demo-cli` (never published)
- **THEN** `verctl semver` checks `demo-core` and reports `demo-cli` as `unpublished`

### Requirement: A crate with no library target is left out

`verctl semver` SHALL leave out a crates.io crate in either of these cases:

- its manifest has no library target as Cargo resolves it (an explicit `[lib]`
  table or an auto-discovered `src/lib.rs`);
- its library is a proc-macro.

cargo-semver-checks does not check such a crate.
`verctl semver` SHALL run no check for it.
The 1.0 rule below does not apply to such a crate.

#### Scenario: A binary member of a workspace package

- **WHEN** the package at a virtual `Cargo.toml` has members `demo-core` (a library, 0.0.2 on crates.io) and `demo` (only `src/main.rs`, 0.0.2 on crates.io)
- **THEN** `verctl semver` checks `demo-core`, runs no check for `demo`, and passes

### Requirement: A crate at 1.0 fails

`verctl semver` SHALL fail when a crates.io crate with a library target has
a manifest version of 1.0 or later.
The failure SHALL name the crate and show that the rule covers 0.x only.

#### Scenario: A 1.0 crate

- **WHEN** `demo` is at 1.0.0 in its manifest
- **THEN** `verctl semver` exits non-zero and its error names `demo` and 1.0

### Requirement: A `patch!` fragment skips the check for one release

`verctl semver` SHALL skip a crate whose package's largest pending bump is a patch when a pending fragment bumps that package by `patch!`.
It SHALL report the crate as `skipped: patch! fragment` and run no check for it.
A pending `minor` or `major` fragment SHALL keep its own decision.

On a Version PR, `verctl semver` SHALL also skip a crate one patch above its crates.io baseline when the CHANGELOG section of the manifest version contains `### Breaking`.

#### Scenario: A marked break

- **WHEN** `verctl` is at 0.8.0 on crates.io and in its manifest, `.changeset/library-api.md` sets `verctl: patch!`, and a public field was removed
- **THEN** `verctl semver` exits zero and reports `verctl` as `skipped: patch! fragment`

#### Scenario: The next release checks again

- **WHEN** the Version PR consumed `.changeset/library-api.md`, crates.io has 0.8.1, and `.changeset/` contains only `verctl: patch`
- **THEN** `verctl semver` runs `cargo semver-checks` for `verctl` against 0.8.1

#### Scenario: The Version PR of a marked patch

- **WHEN** the Version PR consumed `.changeset/library-api.md`, `Cargo.toml` contains `version = "0.8.1"`, crates.io has 0.8.0, and `CHANGELOG.md` has `## verctl 0.8.1` with `### Breaking`
- **THEN** `verctl semver` reports `verctl` as `skipped: patch! fragment`

#### Scenario: A minor beside the mark

- **WHEN** `.changeset/` contains `demo: patch!` and `demo: minor`
- **THEN** `verctl semver` reports `demo` as `skipped: minor fragment`

### Requirement: Baseline release tags are fetched on demand

When a baseline release tag is absent locally and the repository has an
`origin` remote, `verctl semver` SHALL fetch that tag from `origin` without
converting a full clone into a shallow clone.
When the tag exists neither locally nor on `origin`, `verctl semver` SHALL fail
naming the missing tag.

#### Scenario: Shallow checkout fetches missing baseline tag

- **WHEN** a shallow checkout lacks `refs/tags/v0.9.0` locally and `origin` serves `v0.9.0`
- **THEN** `verctl semver` fetches `refs/tags/v0.9.0`, extracts its tree, and completes the check

#### Scenario: Missing baseline tag fails clearly

- **WHEN** `v0.9.0` exists neither locally nor on `origin`
- **THEN** `verctl semver` exits non-zero and names `v0.9.0`
