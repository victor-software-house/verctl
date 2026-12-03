# Tasks: rewrite out-of-range workspace dependent requirements

## Tasks

- [x] Implement `crates/verctl-core/src/versioning/dependents.rs` and unit tests in `dependents/tests.rs` (verified by `verify:lint` and `verify:test` in CI).
- [x] Wire fixed-point dependent patch bumps, rewrites, and `Updated dependencies:` changelog sections through `prepare.rs`, `release.rs`, and `commands/version.rs` (verified by `verify:test` and `Semver check` in CI).
- [x] Add end-to-end integration tests in `crates/verctl/tests/it/dependents.rs` covering Cargo, npm/Bun, `--dry-run`, and `verctl check versions` replay (verified by `verify:test` in CI).
- [x] Update operator docs, `README.md`, `openspec/specs/dependent-requirement-rewrites/spec.md`, `.changeset/dependent-requirement-rewrites.md`, and archive `VER-105` in `tasks.yaml` (verified by `operator_docs`, `mise run specs`, and `mise run q check`).
