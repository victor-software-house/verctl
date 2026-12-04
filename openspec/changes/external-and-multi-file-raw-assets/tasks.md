# Tasks: external asset handoff and multi-file raw targets

Tracked as [VER-174][tasks].
Compile, format, lint, and test tasks run on CI or the build host, not on the authoring Mac.

## 1. Reusable workflow external-asset handoff

- [ ] 1.1 Expose `pending` as a `workflow_call` output and add the optional `external-assets-artifact` input in [`.github/workflows/release.yml`][release-yml], downloading into `${{ runner.temp }}/assets`, attesting them when `packslip.attest` is `true`, and setting `VERCTL_ASSETS_DIR` in `publish`.
  Verify: `mise run lint:workflows` and `mise run lint:workflow-policy` pass in CI with zero findings.

## 2. Multi-file raw targets (`verctl-core`, `verctl-release`)

- [ ] 2.1 Add `RawOutput` and `outputs` on `AssetTarget` in [`crates/verctl-core/src/config/assets.rs`][config-assets] and validation in [`crates/verctl-core/src/rules/asset_rules.rs`][asset-rules].
  Verify: unit tests prove `outputs` parsing, clash detection across outputs, and rejection on non-`raw`, `external: true`, empty, or `file`-paired targets.
- [ ] 2.2 Stage all `outputs` from one build in [`crates/verctl-release/src/assets.rs`][release-assets], emit every output filename in `declared` in [`crates/verctl-release/src/pending.rs`][release-pending], and upload all staged files per matrix leg in [`.github/workflows/release.yml`][release-yml].
  Verify: unit tests confirm one `build` call stages multiple files, rejects missing or symlinked outputs, and emits all names in `status --github-output`.

## 3. Docs and release

- [ ] 3.1 Update operator docs (`verctl instructions`, `skills/verctl/SKILL.md`), add a `.changeset/` patch fragment, and validate with `openspec validate --all --strict`.
  Verify: `operator_docs`, `mise run check:repo`, and `mise run verify` pass in CI.

[tasks]: ../../../tasks.yaml
[config-assets]: ../../../crates/verctl-core/src/config/assets.rs
[asset-rules]: ../../../crates/verctl-core/src/rules/asset_rules.rs
[release-assets]: ../../../crates/verctl-release/src/assets.rs
[release-pending]: ../../../crates/verctl-release/src/pending.rs
[release-yml]: ../../../.github/workflows/release.yml
