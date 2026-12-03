## ADDED Requirements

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
