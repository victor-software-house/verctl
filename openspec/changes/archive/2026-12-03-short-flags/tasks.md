# Tasks: short forms for hand-typed flags

## Tasks

- [x] Add short forms on hand-typed flags in `crates/cli/src/cli.rs` and `crates/cli/src/cli/release.rs` while keeping CI-only flags long-only (verified by `verify:lint` and `verify:test` in CI).
- [x] Add collision, parse, and CI-long-only tests in `crates/cli/src/cli/tests.rs` (verified by `verify:test` in CI).
- [x] Update `.ctl/operator/instructions.md.jinja`, `crates/cli/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, and `skills/verctl/SKILL.md` (verified by `operator_docs` in CI).
- [x] Sync `openspec/specs/env-flags/spec.md`, add `.changeset/short-flags.md`, and archive `VER-137` in `tasks.yaml` (verified by `mise run specs` and `mise run q check`).
