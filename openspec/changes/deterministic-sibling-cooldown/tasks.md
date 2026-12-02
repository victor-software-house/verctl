# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Member and upload metadata

- [ ] 1.1 Populate `pub workspace_deps: Vec<String>` on `verctl_core::members::Member` from `in_publish_order` edges and add a unit test in `verctl-core/src/members.rs`.
  Verify: PR CI `verify:test` passes `verctl-core` unit tests.
- [ ] 1.2 Propagate `pub workspace_deps: Vec<String>` onto `verctl_release::publisher::Upload` for workspace member uploads (empty for standalone uploads).
  Verify: PR CI `verify:test` passes `verctl-release` unit tests.

## 2. Deterministic publish cooldown and tests

- [ ] 2.1 In `verctl-release/src/publish.rs`, pass `COOLDOWN_OFF` up front when `upload.workspace_deps` is non-empty and `upload.argv` passes `--locked` or `--frozen`, and remove `past_cooldown`.
  Verify: PR CI `verify:lint` and `verify:test` pass.
- [ ] 2.2 Update unit tests in `verctl-release/src/publish.rs` to verify one-attempt sibling publish under `--locked` and `--frozen`, cooldown preserved on leaf members, and cooldown preserved without `--locked`/`--frozen`, and add a `patch` changeset.
  Verify: PR CI `verify / Verify` passes all shards.
