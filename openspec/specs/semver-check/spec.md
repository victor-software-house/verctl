# semver-check Specification

## Purpose

Which releases verctl checks for public API breaks, and which crates of a package it checks.

## Requirements

### Requirement: A patch release is checked for API breaks

`verctl semver` SHALL run `cargo semver-checks --release-type minor`
against the crates.io baseline for each crates.io crate that meets both of
these:

- its package has no pending `minor` or `major` fragment;
- its manifest major.minor equals the baseline's.

`verctl semver` SHALL fail naming each crate whose check fails.

#### Scenario: A break on a 0.0.z crate

- **WHEN** `demo` is at 0.0.2 on crates.io and in its manifest, `.changeset/` contains only `demo: patch`, and the change removes a public function
- **THEN** `verctl semver` runs `cargo semver-checks --manifest-path Cargo.toml --package demo --baseline-version 0.0.2 --release-type minor`
- **AND** it exits non-zero and names `demo@0.0.2`

#### Scenario: An addition on a 0.y.z crate

- **WHEN** `demo` is at 0.4.10 and a public function was added
- **THEN** `verctl semver` reports `demo` as `passed`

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

### Requirement: A check blocked only by trusted crates runs a second time

When `cargo semver-checks` fails and cargo names one or more requirements as too new for `min-publish-age`, `verctl semver` SHALL read the crates.io owners of each crate so named.
When each has a user owner whose login `CARGO_TRUSTED_OWNERS` lists, `verctl semver` SHALL run the same command once more with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`.
The second run SHALL decide the crate's row.

#### Scenario: The baseline is a fresh release with a trusted owner

- **WHEN** `CARGO_TRUSTED_OWNERS=any-victor`, `qctl` 0.7.0 was published 2 days ago with owner `any-victor`, and `cargo semver-checks --package qctl --baseline-version 0.7.0` fails with "failed to select a version for the requirement `qctl = "=0.7.0"`" and "version 0.7.0 is too new"
- **THEN** `verctl semver` runs the command again with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`
- **AND** reports `qctl` as `passed` when that run passes

### Requirement: A check blocked by an untrusted crate fails as before

When any crate the cooldown rejected has no user owner that `CARGO_TRUSTED_OWNERS` lists, or the variable is unset or empty, `verctl semver` SHALL run no second check.
Its error SHALL name each rejected crate and the reason no retry ran.

#### Scenario: A third-party crate is too new

- **WHEN** `CARGO_TRUSTED_OWNERS=any-victor`, the failure names `serde` as too new, and crates.io lists no owner `any-victor` for `serde`
- **THEN** `verctl semver` runs no second check
- **AND** exits non-zero, naming `serde` as rejected by the cooldown and not owned by a trusted login

#### Scenario: No trusted owners are set

- **WHEN** `CARGO_TRUSTED_OWNERS` is unset and the failure names `qctl` as too new
- **THEN** `verctl semver` runs no second check, and its error names `CARGO_TRUSTED_OWNERS` as unset
