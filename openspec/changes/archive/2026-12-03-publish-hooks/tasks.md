# Tasks: publish before and after hooks

## Tasks

- [x] Add `PublishHooks` (`publish.before`, `publish.after`) and garde validation in `crates/verctl-core/src/config` and `process::run_inherit_in_env` in `crates/verctl-core/src/runtime/process.rs` (verified by `verify:lint` and `verify:test` in CI).
- [x] Wire `publish.before` and `publish.after` through `crates/verctl-release/src/publish/hooks.rs`, `prepare.rs`, and `publish.rs` (verified by `verify:test` in CI).
- [x] Add end-to-end integration tests in `crates/verctl/tests/it/publish_hooks.rs` covering hook order, `VERCTL_PUBLISH_PACKAGES` JSON, credential stripping, failure handling, `--dry-run`, and config validation (verified by `verify:test` in CI).
- [x] Update operator docs, `README.md`, `openspec/specs/publish-hooks/spec.md`, `.changeset/publish-hooks.md`, and archive `VER-034` in `tasks.yaml` (verified by `operator_docs`, `mise run specs`, and `mise run q check`).
