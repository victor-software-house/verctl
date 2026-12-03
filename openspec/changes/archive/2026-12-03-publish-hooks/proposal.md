# Proposal: publish before and after hooks

## Motivation

`prepare.after` lets repositories run custom work during `verctl version`, but `verctl release` had no hook pair for repository-owned pre-publish artifact checks (such as asserting packed tarballs contain no `workspace:` specifiers) or post-publish registry smoke tests.
This change implements `VER-034`.

## Changes

- Add top-level `publish` (`PublishHooks { before, after }`) to `.ctl/ver.yaml` with garde validation rejecting empty or blank argv lists.
- Add `process::run_inherit_in_env` so hooks run in the repository root with credentials stripped and `VERCTL_PUBLISH_PACKAGES` populated with the resolved `{ name, version, path, publisher }` JSON array.
- Run `publish.before` once before drafts and uploads when uploads are scheduled, and run `publish.after` once after all uploads finish and before finalizing the draft Release into a tag (recording a draft stop on failure so reruns resume cleanly).
- Skip both hooks on `--dry-run`, `--releases-only`, `--stage-missing` staging, and deferred OIDC bootstrap runs.
- Add end-to-end integration tests in `crates/verctl/tests/it/publish_hooks.rs`, update operator docs and `README.md`, add `.changeset/publish-hooks.md`, and archive `VER-034` in `tasks.yaml`.
