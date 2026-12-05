# Proposal

## Motivation

[VER-173][tasks] and [VER-174][tasks] added Tier 1 macOS binary signing, multi-file `format: raw` `outputs`, standalone `assets.attest`, and post-build verification.
Two gaps still force macOS and release repositories into heavy boilerplate and locked-in tool pins:

1. **Per-repository Tier 2 and Tier 3 packaging scripts:** each macOS app or daemon (such as [`signd`][signd-repo]) repeats six scripts (~350 lines).
   Those scripts generate `ExportOptions.plist`, archive and export with `xcodebuild`, assemble `.app` and `.pkg` outputs, notarize, staple, sign `.mobileconfig` profiles with Cryptographic Message Syntax (CMS), and verify icons, entitlements, `Distribution` XML, and `lsbom` ownership.
   Of the 17 binaries that pipeline invokes, 16 already ship in macOS and Xcode.
   Only optional `xcodegen` is third-party.
2. **Served `tasks/ver/ver` remote git task and long binary name:** `tasks/ver/ver` pins `packslip` inside `#MISE tools`, ignores repository `[tools]` overrides, duplicates entries across `mise*.lock` files, duplicates `packslip` completions, and forces `mise` to clone the entire `verctl` repository on cold runs.
   Meanwhile `.config/packslip.toml` already ships the signed binary, native completions for five shells, the usage spec, and `skills/verctl`, and `mise`'s native `lazy = true` + `lazy_bins` installs companion tools on demand strictly from `mise.lock`.

Queue row: [VER-181][tasks].

## Changes

1. **Unified declarative macOS packaging provider (`assets.<id>.macos`):**
   - Support Tier 2 (`bundle:` for Rust/native daemons) and Tier 3 (`xcode:` for Swift/XcodeGen apps) inside one typed schema.
   - Give every setting a sensible default and opt-in override, plus explicit `build` and `sign` escape hatches.
   - Generate `ExportOptions.plist` from `MACOS_TEAM_ID` and `MACOS_PROFILE_UUID` with zero hardcoded Team IDs.
   - Assemble non-relocatable `.pkg` installers, notarize once via `xcrun notarytool`, staple both `.pkg` and `.app`, zip `.app.zip`, and optionally render and CMS-sign `.mobileconfig`.
   - Extend verification with optional declarative `verify:` checks (`icon_name`, `entitlements`, `distribution` XML, and `payload_owners` via `lsbom`).
2. **Direct `packslip:` tool distribution, `ver` binary rename, and outside-`mise` notice:**
   - Rename the shipped executable from `verctl` to `ver` (keeping crate `verctl`, repo `victor-software-house/verctl`, `packslip:victor-software-house/verctl`, and env prefix `VERCTL_*`).
   - Retire served `tasks/ver/ver` and `.config/templates/ver.jinja`; invoke `ver` directly via `[tools]` (`lazy = true, lazy_bins = ["ver"]`) with optional `packslip` and `xcodegen` lazy entries and native `packslip` completions.
   - Assume a configured `mise` environment with zero runtime tool probing, emitting one notice only when tool-invoking commands run outside `mise` (suppressible via `--no-mise-notice` / `VERCTL_NO_MISE_NOTICE`).

## Capabilities

### New Capabilities

- `macos-declarative-packaging`: declarative Tier 2 (`bundle`) and Tier 3 (`xcode`) macOS `.app`, `.pkg`, `.app.zip`, `.mobileconfig`, and deep verification provider in `ver`.
- `direct-packslip-ver-binary`: `ver` binary distribution via direct `packslip:` `[tools]` with `lazy = true` and outside-`mise` environment notice.

### Modified Capabilities

- `release-sign`: retires served `tasks/ver/ver` and moves `packslip` provisioning to consumer `[tools]` (`lazy = true, lazy_bins = ["packslip"]`) so any version can be overridden and locked cleanly in `mise.lock`.

## Impact

1. [`crates/core/src/config/assets.rs`][config-assets] and [`crates/core/src/rules/asset_rules.rs`][asset-rules]: add typed `MacosPackage` (`bundle`, `xcode`, `pkg`, `mobileconfig`, `verify`) schema and boundary validation.
2. [`crates/release/src/assets.rs`][release-assets]: implement Tier 2/3 packaging, single-ticket notarization, `.mobileconfig` rendering, deep verification, and outside-`mise` notice.
3. [`crates/cli/Cargo.toml`][cli-cargo], [`.config/packslip.toml`][packslip-toml], [`.github/workflows/release.yml`][release-yml], [`examples/mise.toml`][example-mise], operator docs, and fixture tests.

[tasks]: ../../../../tasks.yaml
[signd-repo]: https://github.com/victor-software-house/signd
[config-assets]: ../../../../crates/core/src/config/assets.rs
[asset-rules]: ../../../../crates/core/src/rules/asset_rules.rs
[release-assets]: ../../../../crates/release/src/assets.rs
[cli-cargo]: ../../../../crates/cli/Cargo.toml
[packslip-toml]: ../../../../.config/packslip.toml
[release-yml]: ../../../../.github/workflows/release.yml
[example-mise]: ../../../../examples/mise.toml
