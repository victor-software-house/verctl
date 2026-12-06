# Tasks: Rename `ver version` to `ver bump`

## 1. CLI, workflows, actions, and diagnostics

- [x] 1.1 Rename `Command::Version(VersionArgs)` to `Command::Bump(BumpArgs)` in `crates/cli/src/cli.rs`, `main.rs`, `commands/`, and `presentation/`, rejecting `ver version` with exit code 2.
  Proof: Unit tests in `crates/cli/src/cli/tests.rs` verify `ver bump` flags/env and assert `ver version` fails as `InvalidSubcommand`.
- [x] 1.2 Update `actions/version-pr/action.yml`, `.github/workflows/release.yml`, `.github/workflow-policy/verctl_policy.rego`, and `crates/release/src/checks/content.rs` to invoke `ver bump`.
  Proof: Workflow policy (`lint:workflow-policy`) and integration tests pass with `ver bump`.

## 2. Tests, snapshots, docs, and changeset

- [x] 2.1 Update all integration tests, help snapshots (`help@short`, `help@long`, `help@bump_short`), operator templates and committed renders, `README.md`, `AGENTS.md`, `tasks.yaml`, and `.changeset/rename-version-to-bump.md`.
  Proof: `mise run format`, `mise run lint:patterns`, `mise run check:repo`, IntelliJ `lint_files`, and CI `verify` shards all pass.
