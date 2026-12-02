# Proposal: Deterministic workspace sibling cooldown

## Why

When `release` publishes a multi-crate Cargo workspace under `CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE`, every member that depends on a freshly published sibling fails its first `cargo publish` with a noisy red error, parses Cargo's stderr, and retries with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`.
Because `--locked` already pins every third-party dependency in `Cargo.lock` (which Cargo's `min-publish-age` exempts) and `verctl` already knows the intra-workspace publish dependency graph from `cargo metadata`, the first failure is deterministic and avoidable.

## What Changes

- Record each workspace member's publish-ordering intra-workspace dependencies (`workspace_deps: Vec<String>`) on `verctl_core::members::Member` and `verctl_release::publisher::Upload`.
- In `verctl_release::publish::publish_checked`, pass `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` on the first and only publish invocation when the upload command passes `--locked` or `--frozen` and `upload.workspace_deps` is non-empty.
- Remove the failing-first-attempt `past_cooldown` stderr retry from `verctl-release/src/publish.rs`.
- Keep cooldown enabled for workspace leaf members (no sibling dependencies), standalone crates, and unlocked publishers.

## Capabilities

### Modified Capabilities

- `workspace-publish`: Replace the failing-first-attempt sibling cooldown retry with deterministic up-front `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` for locked members that depend on published workspace siblings.

## Impact

- `verctl-core/src/members.rs`: add `pub workspace_deps: Vec<String>` to `#[non_exhaustive] Member`.
- `verctl-release/src/publisher.rs`: add `pub workspace_deps: Vec<String>` to `#[non_exhaustive] Upload`.
- `verctl-release/src/publish.rs`: compute cooldown env up front and remove `past_cooldown`.
- Linked work item in [`tasks.yaml`][ledger].

[ledger]: ../../../../tasks.yaml
