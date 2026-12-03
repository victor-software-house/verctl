# Proposal: Modernize workspace layout and structure

## Motivation

`verctl` grew into a 6-crate workspace at the repository root with structural debt across every crate.
Eleven source files exceed 800 non-test lines (up to 2,349 in `config.rs` and 2,263 in `publish.rs`), and two source directories exceed 12 files (`verctl-core/src` at 25 and `verctl-release/src` at 21).
The tree also carries 59 `ast-grep-ignore` suppressions (`VER-171`), five relaxed template thresholds in `.copier-answers.yml`, three copies of git fixture helpers, and two `tar czf` subprocess calls in `assets.rs` despite `flate2` and `tar` already being workspace dependencies.

This change (`VER-166`, coordinating with `VER-171`) modernizes the workspace layout, module structure, test and fixture organization, code deduplication, release tarball packing, terminology, and template alignment without changing public CLI contracts or introducing regressions.

## Changes

- Move all 6 workspace crates under `crates/` (`crates/verctl-core`, `crates/verctl-git`, `crates/verctl-github`, `crates/verctl-registry`, `crates/verctl-release`, `crates/verctl`) and update `Cargo.toml`, `.ctl/ver.yaml`, docs, and path helpers.
- Replace system `tar czf` subprocesses in `crates/verctl-release/src/assets.rs` with pure-Rust `flate2` and `tar` atomic archive writing matching `assets/zip.rs`.
- Consolidate embedded production assets into `src/assets.rs` modules and deduplicate repeated helpers across crates (`test_git`, lockfile, registry, templates, publisher, and CLI).
- Split all 11 baselined files over 800 non-test lines into cohesive nested submodules and group `crates/verctl-core/src` and `crates/verctl-release/src` under 12 files per directory, retiring `structure-baseline.toml`.
- Resolve all 59 `TODO(VER-171)` `ast-grep-ignore` directives, move large inline `#[cfg(test)]` modules and embedded fixtures into dedicated files (`tests.rs` and `tests/fixtures/`), and restore strict Copier defaults in `.copier-answers.yml`.
- Audit and standardize non-standard phrasing across source comments, internal identifiers, and user messages where backwards-compatible, and align reusable structural rules in the shared template repository.

## Capabilities

### New Capabilities

- `workspace-structure`: Standardized `crates/` workspace layout, single-responsibility module boundaries, pure-Rust `.tar.gz` asset packing, dedicated test and fixture layout, and zero-baseline structural enforcement.

## Impact

- Workspace paths in `Cargo.toml`, `.ctl/ver.yaml`, `.copier-answers.yml`, `structure-baseline.toml`, `README.md`, `AGENTS.md`, and integration test root-path helpers move from `<crate>/` to `crates/<crate>/`.
- `crates/verctl-release/Cargo.toml` adds `tar.workspace = true` (already present in `Cargo.lock`, adding zero new crates).
- External CLI flags, JSON schemas, and crates.io package names remain unchanged.
