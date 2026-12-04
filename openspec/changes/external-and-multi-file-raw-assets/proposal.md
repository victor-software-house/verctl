# Proposal

## Motivation

[`release-asset-formats`][release-asset-formats] added `format: raw` and `external: true` targets so macOS apps can declare signed `.pkg`, `.app.zip`, and `.mobileconfig` files in `.ctl/ver.yaml`.
When a repository uses those features today, two gaps remain in [`.github/workflows/release.yml`][release-yml] and [`verctl-core`][config-assets]:

1. **No external-asset handoff into `release.yml`:** `publish` only downloads `verctl-asset-*` artifacts from the internal `assets` matrix job, and `release.yml` does not expose `pending` as a `workflow_call` output.
   Callers with `external: true` targets must pass `publish: false` and maintain custom `plan` and `verctl release` jobs outside `release.yml`.
2. **One raw file per build job:** each `format: raw` target runs its own matrix leg and stages one `file`.
   A signed macOS app build (such as `signd`, ~9 minutes of archive and notary time) produces three files (`.pkg`, `.app.zip`, `.mobileconfig`) from one build.
   Declaring three separate `raw` targets would triple runner minutes and notary submissions once [VER-173][tasks] lands.

Queue row: [VER-174][tasks].

## Changes

1. Extend [`.github/workflows/release.yml`][release-yml]:
   - Expose `pending` (`jobs.plan.outputs.pending`) as a `workflow_call` output.
   - Add an optional `external-assets-artifact` input (string, default `""`), mirroring `verctl-artifact`.
     When set, `publish` downloads that workflow artifact into `${{ runner.temp }}/assets` and sets `VERCTL_ASSETS_DIR` even when `assets` matrix skipped.
2. Extend `format: raw` targets in [`verctl-core`][config-assets] and [`verctl-release`][release-assets]:
   - Accept `outputs` (a non-empty list of `{file, name?}` entries) on a `format: raw` target as an alternative to single `file` and `name`.
   - Stage every declared output file from one `verctl release asset <id>` run, check every file for symlinks and post-build existence, and upload all staged files under `verctl-asset-<id>`.
   - List every output file in `verctl status --github-output` `declared` and check that no two output filenames clash.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `release-asset-formats`: multi-file `outputs` on `format: raw` targets, `pending` workflow output, and `external-assets-artifact` handoff in `.github/workflows/release.yml`.

## Impact

1. [`crates/verctl-core/src/config/assets.rs`][config-assets] and [`crates/verctl-core/src/rules/asset_rules.rs`][asset-rules]: add `RawOutput` and `outputs` validation.
2. [`crates/verctl-release/src/assets.rs`][release-assets] and [`crates/verctl-release/src/pending.rs`][release-pending]: stage multiple raw files in one target run and emit all names in `declared`.
3. [`.github/workflows/release.yml`][release-yml]: expose `pending`, accept `external-assets-artifact`, and upload every file staged by a multi-output raw target.

[tasks]: ../../../tasks.yaml
[release-asset-formats]: ../../../openspec/specs/release-asset-formats/spec.md
[config-assets]: ../../../crates/verctl-core/src/config/assets.rs
[asset-rules]: ../../../crates/verctl-core/src/rules/asset_rules.rs
[release-assets]: ../../../crates/verctl-release/src/assets.rs
[release-pending]: ../../../crates/verctl-release/src/pending.rs
[release-yml]: ../../../.github/workflows/release.yml
