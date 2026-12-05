# Design: Publish eligible OIDC prerequisite crates during `--stage-missing`

## Context

In a Cargo workspace with existing `trustpub_only = true` crates, `rust-lang/crates-io-auth-action` mints a short-lived crates.io OIDC token in `release.yml` whenever at least one existing crate has this repository's workflow registered as a trusted publisher.
`ver release --stage-missing` already proves every commit invariant, every declared asset, and every existing crate's `owners`, `trust`, and `trustpub_only` checks via `Proof::only_missing_crates()` before opening the draft Release.
Publishing eligible existing prerequisite crates during that CI pass breaks the mutual wait between CI staging and local `ver release bootstrap` without weakening `trustpub_only` or allowing static API tokens in CI.

## Decisions

1. **Publish only eligible existing crates.io uploads when `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set.**
   Walk `reads.uploads` in topological publish order while maintaining a `blocked` set seeded with `proof.missing_crates()`.
   Keep only `Check::CratesIo { name }` uploads whose `name` is not in `blocked` and whose `workspace_deps` intersect `blocked` nowhere; insert every excluded crate or package name into `blocked` so transitive dependents stay skipped.
   Non-crates.io uploads (`Check::Query`, `Check::Unchecked`, `publisher: none`) are excluded so partial staging never publishes other registries prematurely.
   - *Alternative considered*: Let local `ver release bootstrap` temporarily disable `trustpub_only` via `PATCH /api/v1/crates/{name}`, upload the existing crate with `VERCTL_REGISTRY_TOKEN`, and re-enable `trustpub_only`.
     That alternative lost because it creates a window where an existing crate accepts static API tokens, requires owner-token mutation of existing crates, and violates `release-bootstrap`'s rule that bootstrap touches only newly created crates.
   - *Override and disable path*: Unsetting `VERCTL_TRUSTED_PUBLISHING_TOKEN` (for example `crates-io-trusted-publishing: false` in `release.yml`), passing `--releases-only`, or omitting `--stage-missing` skips prerequisite uploads during staging.

2. **Gate prerequisite uploads with `verify` steps and `publish.before`, while skipping `publish.after` and `released`.**
   When `eligible_stage_uploads` is non-empty, real crate versions are uploaded to crates.io, so `verify` lifecycle steps and `publish.before` run first to keep upload gates intact.
   `publish.after`, `finish_releases`, and `released` lifecycle steps still do not run because missing crates remain unpublished and the draft Release stays mutable with no tag.
   When `eligible_stage_uploads` is empty (such as when no OIDC token is present or every crate is missing or blocked), neither hook nor `verify` runs, preserving current draft-only staging behavior.
   - *Alternative considered*: Skip `publish.before` during `--stage-missing` even when uploading crates.
     That alternative lost because a failing pre-publish gate must never let real crates reach crates.io.

3. **Unify `workspace_deps` across virtual workspaces and multi-package Cargo configs.**
   Add `graph::cargo_package_deps` in `verctl-core` reusing `collect_cargo_nodes`, and populate `Upload::workspace_deps` once per release run inside `gather_uploads` for non-virtual Cargo packages that depend on another publishing Cargo crate declared in `.config/ver.toml`.
   - *Alternative considered*: Read `workspace_deps` only for virtual workspaces.
     That alternative lost because repositories that list individual Cargo workspace members as separate `packages` entries in `.config/ver.toml` would silently try to publish an existing dependent crate before its missing dependency during staging.

4. **Do not record deferred missing crates in `created` or `pending_trust`.**
   In `UploadRunner::handle_upload`, push a `creating` crate to `created` and `pending_trust` only when `upload_action` did not return `UploadAction::DeferToOidc`.
   - *Alternative considered*: Leave `handle_upload` unchanged and assume CI always publishes prerequisites first.
     That alternative lost because running local `ver release bootstrap` before CI still defers existing `trustpub_only` crates and their new dependents, and `release bootstrap` must never send `release trust` requests for crates it did not publish.

5. **Surface published prerequisite crates in dry-run, terminal output, and `$GITHUB_STEP_SUMMARY`.**
   `stage_dry_run` lists `already` rows plus eligible prerequisite uploads it would publish via OIDC (omitting blocked and missing crates).
   `ReleaseReport::present` renders the packages table above `outcome: awaiting bootstrap` whenever `packages` is non-empty, and keeps the existing compact field layout when `packages` is empty.
   `release_summary_markdown` lists published prerequisite crates in the summary table and keeps the existing "no crates published" wording when none were published.
