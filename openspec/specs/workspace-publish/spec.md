# workspace-publish Specification

## Purpose

How verctl publishes a Cargo workspace member by member, in dependency order.
The index decides which members are published, and a rate limit stops the release before tagging.

## Requirements

### Requirement: A virtual workspace publishes member by member

A package on the stock cargo publisher SHALL be published member by member
when both of these hold:

- neither it nor `publishers.cargo` replaces the upload command or declares a
  `query`;
- its `path` is a manifest with a `[workspace]` table and no `[package]`
  table.

A `publish` mapping of options SHALL NOT count as a replaced command.

#### Scenario: Two crates and a tool crate

- **WHEN** `.ctl/ver.yaml` declares `demo` at `Cargo.toml`, a virtual manifest whose members are `core`, `app`, and `xtask`, and `xtask` sets `publish = false`
- **THEN** `verctl release --dry-run` lists `core` and `app` and not `xtask`

#### Scenario: An overridden upload keeps one command

- **WHEN** the same package declares `publish: [cargo, publish, --locked, --workspace]`
- **THEN** `verctl release` runs that one command

### Requirement: Members publish in dependency order

A member SHALL be published after every published member it depends on
through a normal or build dependency. The same applies to a development
dependency that declares a version. A path-only development dependency SHALL
NOT order publishes.

Members with no such dependency between them SHALL keep the order of
`workspace_members` in `cargo metadata`.

A cycle among the dependencies that order publishes SHALL fail before any
upload and name the cycle.

#### Scenario: A dependent listed first

- **WHEN** the members are listed as `app`, `core`, and `app` has a normal dependency on `core`
- **THEN** `verctl release --dry-run` lists `core` before `app`

#### Scenario: A test-only path dependency

- **WHEN** `core` has a path-only development dependency on `app`, and `app` has a normal dependency on `core`
- **THEN** `verctl release --dry-run` lists `core` before `app`

#### Scenario: Two crates that test with each other

- **WHEN** `a` and `b` each have a development dependency on the other that declares `version = "0.1"`
- **THEN** `verctl release` exits non-zero before any upload and names `a -> b -> a`

### Requirement: The index decides which members are published

For a member bound for crates.io, `verctl release` SHALL read the member's
crates.io index file before its upload. It SHALL skip the upload and report
the member `already` when the index lists the member's version. The package
SHALL count as published only when every published member is listed.

#### Scenario: A rerun after a partial release

- **WHEN** crates.io lists `core` `0.0.2` but not `app` `0.0.2`, and `verctl release` runs at the version commit
- **THEN** it reports `core` as `already`, runs `cargo publish` only for `app`, and creates the tag after `app` is listed

#### Scenario: Nothing left

- **WHEN** crates.io lists every published member at `0.0.2`, and the tag `v0.0.2` and its Release exist
- **THEN** `verctl status --github-output` reports `nothing to release`

### Requirement: A rate limit stops the release without a tag

When a member's upload fails with status 429, `verctl release` SHALL exit
non-zero and name the member. It SHALL also repeat the time crates.io gives
after "try again after". It SHALL create no tag and no Release in that run.

#### Scenario: The sixth new crate

- **WHEN** `cargo publish` for `app` fails with `the remote server responded with an error (status 429 Too Many Requests): You have published too many new crates in a short period of time. Please try again after Sat, 19 Oct 2026 01:23:45 GMT or email help@crates.io to have your limit increased.`
- **THEN** `verctl release` exits non-zero with a message that names `app@0.0.2` and `Sat, 19 Oct 2026 01:23:45 GMT`, and no tag `v0.0.2` exists

### Requirement: Each published member gets its own cargo publish

The upload of a package published member by member SHALL run
`cargo publish --locked --manifest-path <path> --package <member>` once for
each workspace member whose `publish` is not `false`, each under its own
timeout. With `publish: {verify: false}` on the package, each of those
commands SHALL also carry `--no-verify`. A member with `publish = false`
SHALL never be published.

#### Scenario: Options reach every member

- **WHEN** package `demo` at a virtual manifest whose members are `core` and `app` declares `publish: {verify: false}` and crates.io lists neither member
- **THEN** `verctl release` runs `cargo publish` once for `core` and once for `app`, each with `--package <member>` and `--no-verify`, and checks each against the crates.io index

### Requirement: A member upload passes the cooldown for its own siblings

When a workspace member has a publish-ordering dependency on another published workspace member and its upload command passes `--locked` or `--frozen`, verctl SHALL pass `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` on the first and only publish attempt.
A workspace leaf member, a standalone package, and any upload without `--locked` or `--frozen` SHALL run without setting `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`.

#### Scenario: A sibling published seconds earlier

- **WHEN** `release` publishes `ctl-text` and then `ctl-layout`, which depends on `ctl-text`, with `--locked`
- **THEN** `ctl-text` runs once without `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`
- **AND** `ctl-layout` runs once with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`

#### Scenario: A publisher without --locked

- **WHEN** a `publish` command passes neither `--locked` nor `--frozen` for `ctl-layout`
- **THEN** `ctl-layout` runs once without `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`

#### Scenario: A third-party crate too new

- **WHEN** a workspace leaf crate with no workspace sibling dependency publishes under a three-day cooldown
- **THEN** it runs without `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`, so Cargo enforces the cooldown on third-party crates

#### Scenario: A publisher under --frozen

- **WHEN** a `publish` command passes `--frozen` for `ctl-layout`, which depends on workspace member `ctl-text`
- **THEN** `ctl-layout` runs once with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`

### Requirement: Cargo workspace metadata requires no `cargo` binary

`verctl` SHALL resolve Cargo workspace members, inherited versions, publish
settings, publish-ordering dependencies, library targets, features, and target
directories in-process from `Cargo.toml` and Cargo configuration without
spawning `cargo`.

#### Scenario: Running `verctl status` on a virtual workspace with no `cargo` on `PATH`

- **WHEN** a repository has a virtual Cargo workspace at `Cargo.toml` and `PATH` contains no `cargo` executable
- **THEN** `verctl status --format json` exits zero and reports every workspace package and asset target

#### Scenario: Pure-Rust reader matches pinned `cargo metadata`

- **WHEN** a workspace uses member globs, `exclude`, `version.workspace = true`, `[workspace.dependencies]`, `publish = false`, renamed and target-specific dependencies, optional dependencies, and custom `[lib]` / `proc-macro` targets
- **THEN** `verctl_core::members::workspace_metadata`, `members`, and `versions` match `cargo metadata --format-version 1 --no-deps --offline` field for field
