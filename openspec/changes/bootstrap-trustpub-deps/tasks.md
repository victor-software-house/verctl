# Tasks: Publish eligible OIDC prerequisite crates during `--stage-missing`

## 1. Core dependency graph and staging upload orchestration

- [x] 1.1 Add `graph::cargo_package_deps` in `crates/core/src/workspace/graph.rs` and populate `Upload::workspace_deps` once per run in `crates/release/src/publish/prepare.rs` (`gather_uploads`) for non-virtual Cargo packages.
  Proof: CI `verify:test` passes unit and integration tests for both virtual workspaces and multi-package Cargo configs.
- [x] 1.2 Add `eligible_stage_uploads` in `crates/release/src/publish/bootstrap_defer.rs`, wire prerequisite OIDC publishing and `verify`/`publish.before` gating into `apply_release` in `crates/release/src/publish.rs`, and update `stage_dry_run` in `crates/release/src/publish/dry_run.rs`.
  Proof: CI `verify:test` passes `stage_missing` prerequisite publish, 3-tier DAG, and dry-run tests.
- [x] 1.3 Guard `UploadRunner::handle_upload` in `crates/release/src/publish/upload.rs` so a missing crate deferred by `UploadAction::DeferToOidc` is not pushed to `created` or `pending_trust`.
  Proof: CI `verify:test` passes a test where local `release bootstrap` runs before CI on a new crate depending on an existing `trustpub_only` crate without issuing `release trust` requests for the deferred new crate.

## 2. Presentation, docs, workflow comments, and tests

- [x] 2.1 Update `crates/cli/src/presentation/release.rs` and `crates/cli/src/presentation/summary.rs` to show published prerequisite crates on `Outcome::AwaitingBootstrap` while keeping empty-package output unchanged.
  Proof: CI `verify:test` passes presentation snapshot tests and `GITHUB_STEP_SUMMARY` assertions.
- [x] 2.2 Add integration tests in `crates/cli/tests/it/first_publish.rs` covering:
  - CI `--stage-missing` with `VERCTL_TRUSTED_PUBLISHING_TOKEN` publishing an existing `trustpub_only` prerequisite (`demo-core`) followed by local `ver release bootstrap` creating and trusting `demo-cli` and finalizing the tag;
  - a 3-tier workspace DAG (`demo-core` existing -> `demo-mid` missing -> `demo-top` existing `trustpub_only`) completing across CI stage -> local bootstrap -> CI rerun;
  - local `ver release bootstrap` before CI deferring `demo-core` and `demo-cli` without calling `release trust` on `demo-cli`;
  - `--stage-missing --dry-run` reporting eligible prerequisite crates only when `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set.
  Proof: CI `verify:test` passes every new integration test.
- [x] 2.3 Update `.config/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`, `.config/operator/instructions.md.jinja`, `crates/cli/src/instructions.md`, and `.github/workflows/release.yml` comments, add a `.changeset/` fragment, and validate with `mise run check:repo` and CI `operator_docs`.
  Proof: `mise run check:repo` exits 0 locally and CI `verify:test` passes `operator_docs` and all other checks.
