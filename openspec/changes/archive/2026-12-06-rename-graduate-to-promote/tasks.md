# Tasks: Rename `graduate` to `promote`

## 1. CLI, core, release, workflows, and actions

- [x] 1.1 Rename `graduate` to `promote` across `verctl-core`, `verctl-release`, `verctl` CLI (`--promote`, `VERCTL_PROMOTE`), templates (`<!-- verctl:promote:... -->`), `.github/workflows/release.yml`, `.github/workflows/self-release.yml`, and `actions/version-pr/action.yml`.
  Proof: Unit tests reject `--graduate` with exit code 2 and verify `--promote` / `VERCTL_PROMOTE` / `<pkg>: promote`.

## 2. Tests, snapshots, docs, and changeset

- [x] 2.1 Update all integration tests, `insta` snapshots, operator templates, committed renders (`SKILL.md`, `instructions.md`), `tasks.yaml`, and `.changeset/rename-graduate-to-promote.md`.
  Proof: `mise run format`, `mise run lint:patterns`, `mise run check:repo`, IntelliJ `lint_files`, and CI `verify` shards all pass.
