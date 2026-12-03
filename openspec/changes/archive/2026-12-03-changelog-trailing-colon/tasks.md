# Tasks: changelog trailing colon

## Tasks

- [x] Update `summary_body`, `summary_has_terminal`, and template context in `crates/verctl-core/src/versioning/changelog.rs` and `crates/verctl-core/src/assets/changelog.jinja` (verified by `verify:lint` and `verify:test` in CI).
- [x] Update `.ctl/operator/instructions.md.jinja` and `crates/verctl/src/instructions.md` to match the updated template context (verified by `operator_docs` in CI).
- [x] Add trailing-colon and double-colon cases to `crates/verctl/tests/it/changelog.rs` (verified by `verify:test` in CI).
- [x] Add `.changeset/changelog-trailing-colon.md`, sync `openspec/specs/changelog-references/spec.md`, and archive `VER-106` in `tasks.yaml` (verified by `check:repo` and `mise run q check`).
