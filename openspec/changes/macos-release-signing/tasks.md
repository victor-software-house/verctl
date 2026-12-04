# Tasks: native macOS Developer ID signing and notarization in release assets

Tracked as [VER-173][tasks].
Compile, format, lint, and test tasks run on CI or the build host, not on the authoring Mac.

## 1. Config schema and plan matrix (`verctl-core`, `verctl-release`)

- [ ] 1.1 Add `MacosSigning` (`None`, `App`, `Installer`), `info_plist`, and `sign` fields with boundary validation in [`crates/verctl-core/src/config/assets.rs`][config-assets] and `validate_assets.rs`.
  Verify: unit tests prove `none`/`app`/`installer` parsing, rejection on non-macOS targets, rejection of `info_plist` on `raw` or unsigned targets, and rejection of `sign` on unsigned targets.
- [ ] 1.2 Include `macos_signing` on every `assets` matrix item emitted by [`crates/verctl-release/src/pending.rs`][release-pending].
  Verify: `status --github-output` snapshot tests confirm `"none"`, `"app"`, and `"installer"` fields on mixed Linux and macOS configs.

## 2. Built-in signing, notarization, and `.pkg` verification (`verctl-release`)

- [ ] 2.1 Implement built-in `codesign`, `ditto`, `xcrun notarytool submit --wait`, and `codesign --verify --strict` for macOS `tar.gz`/`zip` targets with `macos_signing: app` (plus `info_plist` linker injection and `sign` argv override) in [`crates/verctl-release/src/assets.rs`][release-assets].
  Verify: unit tests verify command argv construction, fail-fast on missing `NOTARY_*` env vars, zero ad-hoc fallback, and `sign` override execution.
- [ ] 2.2 Add post-build `pkgutil --check-signature`, `spctl --assess -vv --type install`, and `xcrun stapler validate` checks for `format: raw` `.pkg` targets with `macos_signing: installer`.
  Verify: unit tests verify `.pkg` checks run before staging and non-`.pkg` raw assets (such as `.mobileconfig`) skip installer-only checks.

## 3. Reusable workflow wiring and operator docs

- [ ] 3.1 Add `assets-environment`, `macos-signing-workload-id`, `macos-signing-environment-id` inputs, `macos-signing-integration-key` and `macos-provisioning-profile` secrets, and pinned `victor-software-house/actions/macos-signing` + `delete` steps to [`.github/workflows/release.yml`][release-yml].
  Verify: `mise run lint:workflows` and `mise run lint:workflow-policy` pass in CI with zero findings.
- [ ] 3.2 Update operator docs and add `.changeset/` patch fragment once implementation lands.
  Verify: `operator_docs`, `mise run specs`, `mise run verify`, and `verctl check` pass in CI.

[tasks]: ../../../tasks.yaml
[config-assets]: ../../../crates/verctl-core/src/config/assets.rs
[release-assets]: ../../../crates/verctl-release/src/assets.rs
[release-pending]: ../../../crates/verctl-release/src/pending.rs
[release-yml]: ../../../.github/workflows/release.yml
