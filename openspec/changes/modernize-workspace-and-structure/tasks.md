# Tasks

## 1. Phase 1: `crates/` layout, `src/assets.rs`, and pure-Rust tarballs

- [x] 1.1 Move all 6 workspace crates under `crates/`, update `Cargo.toml`, `.ctl/ver.yaml`, `structure-baseline.toml`, `operator_docs.rs`, `tests/it/common.rs`, `tests/it/cargo_parity.rs`, `tests/it/action_publish.rs`, `README.md`, and `AGENTS.md`.
  Verify: `mise run check:structure`, `mise run lint:patterns`, `mise run check:repo`, and PR CI (`verify:lint`, `verify:test`, `verify:doc`, `verify:features`, `Package check`).
- [x] 1.2 Move production `include_str!` assets into `crates/verctl-core/src/assets.rs` and `crates/verctl/src/assets.rs`, retiring 5 `TODO(VER-171)` `include-parent-path` suppressions and the extra `rust_asset_modules` paths.
  Verify: `mise run lint:patterns` and PR CI `verify:test` (`operator_docs`).
- [x] 1.3 Replace system `tar czf` subprocesses in `crates/verctl-release/src/assets.rs` with pure-Rust `flate2` + `tar` in `crates/verctl-release/src/assets/tarball.rs`, adding unit tests for executable bits, nested paths, and symlink rejection.
  Verify: PR CI `verify:test` passes `assets` unit and integration tests with zero `tar` subprocess calls in production code.

## 2. Phase 2: Deduplication, fixtures, and retiring `TODO(VER-171)` suppressions

- [x] 2.1 Deduplicate repeated helpers across crates (`test_git`, `lockfile.rs`, `verctl-registry/src/lib.rs`, `templates.rs`, `publisher.rs`, `main.rs`).
  Verify: PR CI `verify:lint` and `verify:test` pass with zero regressions.
- [x] 2.2 Resolve all remaining `TODO(VER-171)` `ast-grep-ignore` suppressions (`no-escaped-newline`, `include-parent-path`, `serde-buffered-input`) and extract large inline `#[cfg(test)]` modules and embedded fixtures into `tests.rs` and `tests/fixtures/`.
  Verify: `rg 'ast-grep-ignore' crates/` returns zero matches and `mise run lint:patterns` passes.

## 3. Phase 3: Monolith splits and retiring `structure-baseline.toml`

- [x] 3.1 Split all 11 baselined files over 800 non-test lines into cohesive submodules and group `crates/verctl-core/src` and `crates/verctl-release/src` to 12 files or fewer per directory, retiring `structure-baseline.toml`.
  Verify: `mise run check:structure` passes with no `structure-baseline.toml` entries and PR CI is green.

## 4. Phase 4: Terminology cleanup and default template alignment

- [ ] 4.1 Audit and clean up non-standard phrasing across comments, internal identifiers, and user messages while preserving CLI/JSON compatibility.
  Verify: PR CI `verify:test`, `verify:doc`, and `lint:prose` pass.
- [ ] 4.2 Restore default Rust rule answers in `.copier-answers.yml` (`rust_no_escaped_quote: true`, `rust_placeholder_names: true`, `rust_inline_test_max_lines: 40`, `rust_embedded_text_max_lines: 20`, `rust_asset_modules: ["**/src/assets.rs"]`), align any reusable rules in the template repository, and archive `VER-166` and `VER-171`.
  Verify: PR CI `template / Template`, `lint:patterns`, `check:structure`, and full `verify` pass.
