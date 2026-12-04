# Design: external asset handoff and multi-file raw targets

This design covers [VER-174][tasks] and extends [`release-asset-formats`][release-asset-formats], [VER-173][macos-signing], and [`.github/workflows/release.yml`][release-yml].

## 1. External asset handoff in `.github/workflows/release.yml`

Add one `workflow_call` output and one optional `workflow_call` input to [`.github/workflows/release.yml`][release-yml]:

1. **`outputs.pending`:** exposes `${{ jobs.plan.outputs.pending }}` beside `released`, `tag`, and `version`.
   Callers that run an external build job before `verctl` publish can plan cleanly without duplicating `verctl status`.
2. **`inputs.external-assets-artifact` (string, default `""`):**
   - Names a workflow artifact uploaded earlier in the same run by an external build job.
   - In `publish`, when `inputs.external-assets-artifact != ''`, an `actions/download-artifact` step downloads it into `${{ runner.temp }}/assets` (merging cleanly beside any `verctl-asset-*` downloads from internal matrix legs).
   - `VERCTL_ASSETS_DIR` sets `${{ runner.temp }}/assets` whenever `needs.assets.result == 'success'`, `inputs.external-assets-artifact != ''`, or `needs.plan.outputs.packslip-attest != ''`.
   - The `Attest the tarballs` step also runs when `inputs.external-assets-artifact != ''` and `packslip.attest` is `true`, so external files get provenance before `verctl release packslip` links them by digest.
   - **Override and disable:** omit `external-assets-artifact` (the default `""`) to leave `publish` behavior unchanged.

### Alternatives considered

- **Asking callers with `external: true` targets to invoke `verctl release` directly:** forces every such repository to pass `publish: false` to `release.yml`, add a separate `plan` job, and duplicate `publish` permissions and environment setup.
- **Having callers stage files with `gh release create --draft` before calling `verctl`:** splits draft control across two tools.
  `verctl` should own the draft and its uploads alone.

## 2. Multi-file raw targets (`assets.<id>.outputs`)

Extend `AssetTarget` in [`crates/verctl-core/src/config/assets.rs`][config-assets]:

1. Add `RawOutput { file: PathBuf, name: Option<String> }` and `outputs: Option<Vec<RawOutput>>` on `AssetTarget`.
2. Validation in [`crates/verctl-core/src/rules/asset_rules.rs`][asset-rules]:
   - `outputs` is valid only when `format == AssetFormat::Raw` and `external == false`.
   - `outputs` must be non-empty (`at_least_one`) and cannot be set beside `file` or `name` on the same target.
   - Each `outputs[i].file` uses the same placeholders (`{bin}`, `{version}`, `{id}`, `{os}`, `{arch}`, `{triple}`) and path checks as `file`, and each optional `outputs[i].name` uses the same plain-filename check as `name`.
   - `asset_name_clash` checks that no two target outputs share one filename.
3. Staging and workflow handoff in [`crates/verctl-release/src/assets.rs`][release-assets] and [`.github/workflows/release.yml`][release-yml]:
   - `verctl release asset <id>` runs `prepare` and `build` once, then stages each `outputs[i].file` to `<root>/<resolved_name>` with the same symlink and same-inode checks used for single-file `raw` targets.
   - Under [VER-173][macos-signing], each staged file passes extension-based verification (`.pkg`, `.app.zip`, `.mobileconfig`) before the step succeeds.
   - `verctl status --github-output` lists every resolved output name in `declared`, and the `assets` matrix item carries `assets` (a newline-separated or space-free path list) so `actions/upload-artifact` uploads every staged file under `verctl-asset-<id>`.
   - **Override and disable:** single-file `raw` targets keep `file` and optional `name` unchanged; `outputs` is purely opt-in.

### Alternatives considered

- **Declaring three separate `raw` targets for one macOS bundle:** runs `xcodebuild archive` and Apple notarization three times in parallel (tripling macOS runner minutes and notary traffic).
- **Packing `.pkg`, `.app.zip`, and `.mobileconfig` inside a single archive:** breaks direct `.pkg` downloads, Homebrew casks, and self-updaters that fetch `.app.zip` directly from the Release.

## 3. Standalone asset attestation and multi-output packslip expansion

Add optional `assets.attest` (`true`, `link`, or `false`) in [`crates/verctl-core/src/config/assets.rs`][config-assets]:

1. `AssetsPlan` resolves effective `attest` from `packslip.attest` or standalone `assets.attest` and rejects conflicting values at `Config::load`.
2. `verctl status --github-output` writes `assets-attest` beside `packslip-attest`.
   [`.github/workflows/release.yml`][release-yml] uses `assets-attest` (falling back to `packslip-attest` for older `verctl` pins) to run `actions/attest-build-provenance` in `assets` (`link`) or `publish` (`true`), while gating `release packslip` strictly on `packslip-attest != ''`.
3. `packslip::declared` expands every output of a multi-file `raw` target so repositories using both `outputs` and `packslip` sign and link every staged file.

[tasks]: ../../../tasks.yaml
[release-asset-formats]: ../../../openspec/specs/release-asset-formats/spec.md
[macos-signing]: ../macos-release-signing/design.md
[config-assets]: ../../../crates/verctl-core/src/config/assets.rs
[asset-rules]: ../../../crates/verctl-core/src/rules/asset_rules.rs
[release-assets]: ../../../crates/verctl-release/src/assets.rs
[release-yml]: ../../../.github/workflows/release.yml
