# Proposal

## Motivation

[`release-asset-formats`][release-asset-formats] added `raw`, `zip`, custom `name`, `external`, and `Content-Type` inference to `verctl`.
macOS `.pkg` and `.app.zip` files can already ship as declared Release assets.
Two gaps remain for `arm64` macOS 27+ releases:

1. **Unsigned macOS tarballs:** `verctl release asset` builds `darwin-arm64` binaries and packs them with no Developer ID signing, hardened runtime, or Apple notary step.
2. **Duplicated signing workflows:** [`.github/workflows/release.yml`][release-yml] runs `assets` jobs with no [`victor-software-house/actions/macos-signing`][actions-macos-signing] step or signing environment.
   macOS repos still have to keep custom release workflows outside `verctl`.

Queue row: [VER-172][tasks].

## Changes

1. Add three fields to `.ctl/ver.yaml` `assets.<id>` in [`verctl-core`][config-assets]:
   - `macos_signing`: `none` (default), `app`, or `installer`.
     `Config::load` rejects non-`none` values on non-macOS targets.
   - `info_plist`: optional repo-relative `Info.plist` path embedded in built Mach-O files (`__TEXT,__info_plist`).
     `Config::load` rejects it when `macos_signing` is `none` or `format` is `raw`.
   - `sign`: optional argv override to replace built-in binary signing.
2. Emit `macos_signing` (`none`, `app`, or `installer`) on each `matrix.include` item in `verctl status --github-output`.
3. Update `verctl release asset` in [`verctl-release`][release-assets]:
   - For `tar.gz` and `zip` with `macos_signing: app`, sign with `Developer ID Application` (`--options runtime --timestamp`) and run `xcrun notarytool submit --wait`, with no ad-hoc fallback.
   - For `raw` `.pkg` files with `macos_signing: installer`, run `pkgutil`, `spctl`, and `xcrun stapler validate` before staging.
4. Extend [`.github/workflows/release.yml`][release-yml] with opt-in `assets-environment`, `macos-signing-workload-id`, and `macos-signing-environment-id` inputs plus `macos-signing-integration-key` and `macos-provisioning-profile` secrets.
   Signed macOS matrix legs run [`actions/macos-signing`][actions-macos-signing] and remove the temporary keychain with `if: always()`.

## Capabilities

### New Capabilities

- `macos-asset-signing`: `macos_signing`, `info_plist`, and `sign` fields in `.ctl/ver.yaml`, built-in Developer ID signing and notary steps for macOS archives, and `.pkg` checks.
- `macos-release-workflow`: opt-in `actions/macos-signing` and environment setup in `.github/workflows/release.yml` for signed macOS matrix legs.

### Modified Capabilities

None.

## Impact

1. [`crates/verctl-core/src/config/assets.rs`][config-assets]: adds `MacosSigning` and target checks.
2. [`crates/verctl-release/src/assets.rs`][release-assets] and [`crates/verctl-release/src/pending.rs`][release-pending]: adds `macos_signing` to plan output, built-in signing and notary steps, and `.pkg` checks.
3. [`.github/workflows/release.yml`][release-yml]: adds optional macOS signing inputs, secrets, environment binding, and keychain cleanup while unsigned targets stay unchanged.

[tasks]: ../../../tasks.yaml
[release-asset-formats]: ../../../openspec/specs/release-asset-formats/spec.md
[config-assets]: ../../../crates/verctl-core/src/config/assets.rs
[release-assets]: ../../../crates/verctl-release/src/assets.rs
[release-pending]: ../../../crates/verctl-release/src/pending.rs
[release-yml]: ../../../.github/workflows/release.yml
[actions-macos-signing]: https://github.com/victor-software-house/actions/blob/25b3b3835d5dd29be9c32049ffac77fc6b9d4949/macos-signing/action.yml
