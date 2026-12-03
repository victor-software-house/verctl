# workspace-structure Specification

## Purpose

Define the repository layout, in-process `.tar.gz` asset packing, and structural and pattern quality gates enforced across the `verctl` Rust workspace.

## Requirements

### Requirement: Workspace crates live under `crates/`

All six workspace crates (`verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, and `verctl`) SHALL reside under `crates/<crate-name>/` with matching workspace member paths and `.ctl/ver.yaml` internal version pin patterns.

#### Scenario: Workspace builds, packages, and checks served files from `crates/`

- **WHEN** `mise run verify`, `cargo package --workspace`, and `verctl check` run in CI
- **THEN** every workspace crate resolves under `crates/`, `operator_docs` reads `crates/verctl/src/instructions.md`, and `.ctl/ver.yaml` pin patterns match `path = "crates/verctl-*"` in root `Cargo.toml`.

### Requirement: Release `.tar.gz` assets pack in-process without a `tar` subprocess

`verctl release asset` and vendored asset builds SHALL pack `.tar.gz` archives in-process using `flate2` and `tar` with sorted entries, preserved Unix executable bits (`0755` vs `0644`), symlink rejection, and atomic file replacement.

#### Scenario: Packing a binary and generated nested file into `.tar.gz`

- **WHEN** `verctl release asset` builds a `tar.gz` target containing an executable binary and `share/usage/<bin>.kdl`
- **THEN** the archive is written atomically without invoking `tar`, unpacks with the executable bit preserved on the binary, and rejects symlink inputs.

### Requirement: Zero structural baseline and zero `VER-171` pattern suppressions

Every Rust source file SHALL stay within 800 non-test lines, every source directory SHALL contain at most 12 measured Rust files, `structure-baseline.toml` SHALL contain no overrides, and all `TODO(VER-171)` `ast-grep-ignore` suppressions and relaxed `.copier-answers.yml` thresholds SHALL be retired.

#### Scenario: Structural and pattern gates pass with default template rules

- **WHEN** `mise run check:structure` and `mise run lint:patterns` run after all phases complete
- **THEN** both pass with zero errors, no `structure-baseline.toml` entries, and default Copier Rust rule settings in `.copier-answers.yml`.
