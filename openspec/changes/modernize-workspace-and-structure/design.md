# Design: Modernize workspace layout and structure

## Context

`verctl` uses the shared `rust-crate` workspace template (`v0.0.175`), which enforces 800 non-test lines per file, 12 files per directory, 40-line inline test module caps, 20-line embedded text caps, asset-module placement (`**/src/assets.rs`), and single integration test binaries.
At adoption (`VER-171`), `verctl` recorded 11 files and 2 directories in `structure-baseline.toml`, 59 `ast-grep-ignore` comments, and 5 relaxed Copier answers.
Executing `VER-166` and `VER-171` together in small, behavior-preserving PRs eliminates structural debt cleanly while keeping CI green at every step.

## Goals / Non-Goals

**Goals:**

- Place all 6 workspace crates under `crates/` with zero broken paths or version pins.
- Pack `.tar.gz` release assets in-process with `flate2` + `tar` (no external `tar` subprocess).
- Retire every `structure-baseline.toml` entry and every `TODO(VER-171)` `ast-grep-ignore` suppression.
- Deduplicate repeated helpers across crates and move large inline tests and fixtures into dedicated files.
- Standardize terminology across comments and messages and restore default Copier thresholds.

**Non-Goals:**

- Changing CLI verb/flag grammars, config YAML keys, or published JSON report schemas.
- Splitting or renaming published crates.io crate names.

## Decisions

### 1. Move all 6 workspace crates under `crates/`

The operator selected `crates/` over root-level crate directories.
Keeping crates at root mixes crate folders with repository config (`.ctl`, `.github`, `actions`, `docs`, `examples`, `mise-tasks`, `openspec`, `skills`, `tasks`).
Placing `verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, and `verctl` under `crates/` isolates Rust code under one top-level directory while keeping `default-members = ["crates/verctl"]` and crate names unchanged.
Override/rollback path: standard git revert restores root paths in one commit because crate names and Cargo metadata stay identical.

### 2. Pure-Rust `.tar.gz` packing in `crates/verctl-release/src/assets/tarball.rs`

`assets/zip.rs` already packs zip archives in-process using `flate2` with deterministic sorted traversal, Unix executable mode preservation, symlink rejection, and atomic `NamedTempFile::persist`.
Adding `assets/tarball.rs` using `flate2::write::GzEncoder` and `tar::Builder` (both already pinned in root `Cargo.toml`) removes both `tar czf` subprocess invocations in `assets.rs` without adding any dependency.
Alternative rejected: keeping `tar` subprocesses, which varies between GNU tar and BSD tar across Linux and macOS runners.

### 3. Asset modules (`src/assets.rs`) before retiring Copier overrides

Production `include_str!` calls in `verctl-core/src/changelog.rs` and `verctl/src/main.rs` required two extra `rust_asset_modules` overrides and two `include-parent-path` suppressions.
Moving changelog templates into `crates/verctl-core/src/assets/` (included from `crates/verctl-core/src/assets.rs`) and instructions into `crates/verctl/src/assets.rs` satisfies the default `["**/src/assets.rs"]` rule directly.

### 4. Phased PR execution

Large mechanical moves and structural splits are sequenced across small PRs so each PR is independently reviewable by CI and Kody:

1. Phase 1: `crates/` layout migration, `src/assets.rs` asset modules, and pure-Rust `.tar.gz` packing.
2. Phase 2: Cross-crate deduplication, retiring `TODO(VER-171)` `ast-grep-ignore` suppressions, and extracting fixtures and large inline `#[cfg(test)]` modules into `tests.rs` / `tests/fixtures/`.
3. Phase 3: Splitting the 11 monolith files and grouping `crates/verctl-core/src` and `crates/verctl-release/src` under 12 files per directory, retiring `structure-baseline.toml`.
4. Phase 4: Terminology cleanup, restoring default `.copier-answers.yml` thresholds via `copier update`, and aligning reusable template rules.

## Risks / Trade-offs

- **Relative paths in tests and `.ctl/ver.yaml`:** Moving crates one directory deeper shifts `CARGO_MANIFEST_DIR` up one level. All `workspace_root` / `repo_root` helpers and `.ctl/ver.yaml` pin patterns must update in Phase 1 and be verified by `verify:test`, `check:served`, and `Package check`.
- **Subtle mode/path differences in pure-Rust tarballs:** `assets/tarball.rs` must preserve executable permissions (`0755`), nested relative paths (`share/usage/verctl.kdl`), and directory entries expected by `assets` unit and integration tests.
