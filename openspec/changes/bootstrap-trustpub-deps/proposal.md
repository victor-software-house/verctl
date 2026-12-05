# Publish eligible OIDC prerequisite crates during `--stage-missing`

Queue row: `VER-180`

## Motivation

Adding a new Cargo workspace crate pinned to an unreleased version of an existing `trustpub_only = true` workspace member currently deadlocks release bootstrap.

1. CI runs `ver release --stage-missing` with `VERCTL_TRUSTED_PUBLISHING_TOKEN` minted for the existing crates.
   Today `StageForBootstrap` stages the draft Release and exits `awaiting-bootstrap` without uploading any existing crate.
2. Local `ver release bootstrap` runs with `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN` and no OIDC token.
   `bootstrap_defer` defers every existing `trustpub_only = true` crate to OIDC CI and transitively defers every workspace crate that depends on it, including the new crate.
3. Neither side can move forward until an operator manually disables `trustpub_only` on the existing crate, publishes it with a static token, and re-enables `trustpub_only`.

Separately, `UploadRunner::handle_upload` still pushed a missing crate into `created` and `pending_trust` even when `upload_action` deferred it to OIDC, causing `release bootstrap` to request trusted publishing for an unpublished crate.

## Changes

1. During `ver release --stage-missing`, when `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set and `--releases-only` is unset, filter `uploads` in topological publish order to eligible existing crates.io uploads.
   Eligible crates are neither missing from crates.io nor transitively dependent on a missing or skipped crate.
2. When at least one eligible existing crates.io upload exists, run `verify` steps and `publish.before` (if configured), stage the draft Release and declared assets, and upload those crates via OIDC.
   Keep the draft unpublished with no tag and no `publish.after` or `released` step, and return `Outcome::AwaitingBootstrap` with those published rows in `published.packages`.
3. Populate `Upload::workspace_deps` for non-virtual Cargo packages that depend on another Cargo package declared in `.config/ver.toml` so multi-package Cargo repositories share the same dependency-aware staging, OIDC deferral, and cooldown behavior as virtual workspaces.
4. Guard `UploadRunner::handle_upload` so a deferred missing crate is never added to `created` or `pending_trust`.
5. Update `stage_dry_run`, terminal presentation, `$GITHUB_STEP_SUMMARY`, operator docs, and integration tests for single-pass and 3-tier workspace DAGs (`existing_A <- new_B <- existing_C`).
