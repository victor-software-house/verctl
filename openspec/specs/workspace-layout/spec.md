# workspace-layout Specification

## Purpose

Defines the six-crate virtual Cargo workspace layout, dependency isolation via `cargo-deny` wrappers, consolidated integration test binary, and vocabulary rules.

## Requirements

### Requirement: Six-crate virtual workspace layout

The repository SHALL be a virtual Cargo workspace (`resolver = "3"`) with six members sharing one version and one `[workspace.lints]` table: `verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, and `verctl`.

#### Scenario: Workspace members and version sharing

- **WHEN** `Cargo.toml` is inspected at the repository root
- **THEN** `[workspace].members` lists the six crates, `[workspace.package]` defines the shared version, and each member inherits `[lints] workspace = true`

### Requirement: Heavy dependencies are isolated by cargo-deny wrappers

`deny.toml` SHALL restrict `gix` to `verctl-git`, `octocrab` and `tokio` to `verctl-github`, and `clap` to `verctl` via `bans.deny` `wrappers`.
`verctl-core` SHALL NOT depend on `gix`, `octocrab`, `tokio`, `reqwest`, or `clap`.

#### Scenario: Wrapper enforcement in CI

- **WHEN** `mise run deny` runs in CI
- **THEN** `cargo-deny` enforces each `wrappers` rule and fails if another workspace member imports a wrapped crate directly

### Requirement: Single integration test binary per crate

`verctl` SHALL link its CLI integration tests into one binary (`verctl/tests/it/main.rs`) with `autotests = false`.

#### Scenario: Running integration tests

- **WHEN** `cargo test --locked --workspace` runs in CI
- **THEN** all CLI integration test modules compile and execute through the single `it` test binary

### Requirement: No `hold`, `held`, or `holds` in active code or operator surfaces

Active Rust source files, tests, operator templates, `AGENTS.md`, `README.md`, `docs/served-files.md`, and `.github/workflows/release.yml` SHALL NOT use `hold`, `held`, or `holds` in identifiers, JSON keys, enum variants, status messages, or prose.

#### Scenario: Vocabulary check

- **WHEN** `rg -i '\b(hold|holds|held)\b' verctl-*/ verctl/src verctl/tests .ctl/templates .ctl/operator AGENTS.md README.md docs/served-files.md .github/workflows/release.yml` runs
- **THEN** it returns zero matches
