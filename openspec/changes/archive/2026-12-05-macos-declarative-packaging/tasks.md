# Tasks: declarative macOS Tier 2/3 packaging and direct packslip `ver` binary

Tracked as [VER-181][tasks].
Compile, format, lint, and test tasks run on CI or the build host, not on the authoring Mac.

## 1. Schema and boundary validation (`verctl-core`)

- [x] 1.1 Add `MacosPackage`, `MacosAppSource` (`Bundle`, `Xcode`), `MacosPkg`, `MobileconfigSpec`, and `MacosVerify` structs under `crates/core/src/config/` with boundary validation under `crates/core/src/rules/` and automatic output filename derivation when `outputs` is omitted.
  Verify: unit tests prove valid Tier 2 and Tier 3 configs, override fields, output derivation, and rejection of conflicting or non-macOS declarations (`verify:test` and `Semver check` pass in CI).

## 2. Unified macOS packaging and verification (`verctl-release`)

- [x] 2.1 Implement Tier 2 (`bundle`) and Tier 3 (`xcode`, dynamic `ExportOptions.plist`), non-relocatable `pkgbuild`/`productbuild`, single-ticket `notarytool` stapled onto `.pkg` and `.app`, `.app.zip`, and `.mobileconfig` rendering and Cryptographic Message Syntax (CMS) signing under [`crates/release/src/assets/`][release-assets].
  Verify: fixture tests verify generated `ExportOptions.plist`, `Distribution` XML, `mobileconfig` XML, and argv plans (`verify:test` passes in CI).
- [x] 2.2 Extend [`crates/release/src/assets/macos_signing.rs`][macos-signing] with optional declarative `verify:` assertions (`icon_name`, `entitlements`, `distribution`, `payload_owners` via `lsbom`).
  Verify: fixture tests prove pass and fail cases for icon, entitlements, Distribution XML, and `lsbom` ownership checks (`verify:test` passes in CI).

## 3. Direct `packslip:` `ver` binary and outside-`mise` notice

- [x] 3.1 Rename shipped CLI binary from `verctl` to `ver` (keeping crate `verctl` and `VERCTL_*` env prefix), retire served `tasks/ver/ver` and `.config/templates/ver.jinja`, update [`.github/workflows/release.yml`][release-yml] and `examples/mise.toml` to invoke `ver` directly with `lazy = true`, and add `is_in_mise()` detection + `--no-mise-notice` / `VERCTL_NO_MISE_NOTICE`.
  Verify: `operator_docs`, `verify:test`, `verify:lint`, and ANSI-free JSON outside-`mise` tests pass in CI.

## 4. Docs and release

- [x] 4.1 Update `README.md`, operator docs (`.config/operator/instructions.md.jinja`, `.config/templates/SKILL.md.jinja`), add `.changeset/` fragment, and validate with `mise run specs`.
  Verify: `mise run check:repo`, `operator_docs`, `Semver check`, and `Package check` pass in CI.

[tasks]: ../../../../tasks.yaml
[release-assets]: ../../../../crates/release/src/assets.rs
[macos-signing]: ../../../../crates/release/src/assets/macos_signing.rs
[release-yml]: ../../../../.github/workflows/release.yml
