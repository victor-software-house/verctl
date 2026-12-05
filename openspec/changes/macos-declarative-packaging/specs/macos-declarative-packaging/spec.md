# Declarative macOS Tier 2 and Tier 3 packaging

## Purpose

Define the declarative `assets.<id>.macos` provider for Tier 2 (`bundle`) and Tier 3 (`xcode`) macOS `.app`, `.pkg`, `.app.zip`, and `.mobileconfig` assembly, single-ticket notarization, and extended verification in `verctl`.

## ADDED Requirements

### Requirement: Asset targets accept declarative Tier 2 bundle or Tier 3 xcode packaging

An `assets.<id>` target SHALL accept an optional `macos` mapping with either `bundle` (Tier 2 binary-to-`.app` assembly) or `xcode` (Tier 3 XcodeGen/Xcode archive and export), plus optional `pkg`, `mobileconfig`, and `verify`.

`Config::load` SHALL reject `macos` when OS is not `darwin` or `macos`, when `external` is `true`, when `format` is not `raw`, or when `macos_signing` is `none`.
It SHALL also reject setting both `bundle` and `xcode`, or setting `pkg` without `macos_signing: installer`.

#### Scenario: Tier 3 Xcode app with pkg and mobileconfig loads cleanly

- **WHEN** config declares `assets.macos-bundle` with `os: darwin`, `arch: arm64`, `format: raw`, `macos_signing: installer`, `macos.xcode`, `macos.pkg`, and `macos.mobileconfig`
- **THEN** `Config::load` accepts the config and derives `outputs` for the `.pkg`, `.app.zip`, and `.mobileconfig` files

#### Scenario: Non-raw format with macos fails load

- **WHEN** config declares `macos.xcode` on `assets.macos-bundle` with `format: tar.gz`
- **THEN** `Config::load` exits non-zero naming `assets.macos-bundle.macos` and `format: raw`

#### Scenario: Setting both bundle and xcode fails load

- **WHEN** config declares both `macos.bundle` and `macos.xcode` on `assets.macos-bundle`
- **THEN** `Config::load` exits non-zero naming `assets.macos-bundle.macos`

### Requirement: Tier 3 xcode builds generate ExportOptions dynamically without hardcoded Team IDs

When `macos.xcode` omits `export_options`, `verctl release asset <id>` SHALL generate `ExportOptions.plist` from `MACOS_TEAM_ID`, `MACOS_PROFILE_UUID`, `bundle_id`, optional `extra_profiles`, and optional `icloud_environment`.
It SHALL then run `generate_cmd` when configured, `xcodebuild archive`, and `xcodebuild -exportArchive`.
When `export_options` is set, `verctl` SHALL pass that file unchanged instead of generating one.

#### Scenario: Dynamic ExportOptions generation avoids hardcoded Team IDs

- **WHEN** `verctl release asset macos-bundle` runs with `MACOS_TEAM_ID=TEAM123456`, `MACOS_PROFILE_UUID=11111111-2222-3333-4444-555555555555`, and `macos.xcode.bundle_id: com.example.app`
- **THEN** `verctl` generates `ExportOptions.plist` containing `teamID=TEAM123456` and `com.example.app=11111111-2222-3333-4444-555555555555` before invoking `xcodebuild -exportArchive`

### Requirement: Tier 2 bundle builds assemble and sign arm64 apps under umask 022

When `macos.bundle` is set, `verctl release asset <id>` SHALL verify the input binary architecture is `arm64`.
It SHALL assemble `<app_name>.app` under `umask 022` with `Info.plist`, optional `actool` icon, optional embedded provisioning profile, and optional `launch_agents`.
It SHALL then sign the binary and bundle with hardened runtime and timestamp using `app_identity` (default `"Developer ID Application"`).

#### Scenario: Non-arm64 binary is rejected before bundle assembly

- **WHEN** `verctl release asset macos-daemon` runs with `macos.bundle.binary` pointing to an `x86_64` Mach-O binary
- **THEN** `verctl` exits non-zero naming the detected architecture and writes no `.app` or `.pkg`

### Requirement: Installer packaging notarizes once and staples both pkg and app

When `macos.pkg` is set, `verctl release asset <id>` SHALL assemble a non-relocatable `.pkg` via `pkgbuild` and `productbuild --sign <installer_identity> --timestamp` (including any declared `extra_payload`, `scripts_dir`, and `resources_dir`).
It SHALL submit the `.pkg` once to `xcrun notarytool submit --wait --output-format json`, staple both `.pkg` and `.app` from that single ticket, and archive `<app_name>.app.zip` when `app_zip` is true.

#### Scenario: Single notary submission covers both pkg and zipped app

- **WHEN** `verctl release asset macos-bundle` runs with `macos.pkg` and `app_zip: true`
- **THEN** `xcrun notarytool submit` runs once on the `.pkg`, `xcrun stapler staple` runs on both the `.pkg` and the `.app`, and `ditto -c -k --keepParent` writes `<app_name>.app.zip`

### Requirement: Optional mobileconfig renders and signs configuration profiles

When `macos.mobileconfig` is set, `verctl release asset <id>` SHALL read the 10-character `TeamIdentifier` from the signed `.app`.
It SHALL render either the declared `template` (patching `team_key_path`) or the built-in `com.apple.servicemanagement` plist, validate with `plutil -lint`, and sign it with Cryptographic Message Syntax (CMS) via `security cms -S -N <app_identity>`.

#### Scenario: Template mobileconfig substitutes team and signs via CMS

- **WHEN** `macos.mobileconfig` declares `template: Bundle/demo.mobileconfig` and `team_key_path: PayloadContent.0.Rules.0.TeamIdentifier`
- **THEN** `verctl` patches the team from the signed `.app`, lints the plist, and writes a CMS-signed `.mobileconfig`

### Requirement: Declarative verify checks extend post-build macOS verification

When `macos.verify` declares `icon_name`, `entitlements`, `distribution`, or `payload_owners`, `verctl release asset <id>` SHALL verify each declared assertion before staging any output file.
It SHALL fail without staging if any assertion fails.

#### Scenario: Payload owner mismatch aborts staging

- **WHEN** `macos.verify.payload_owners` requires `./Library/LaunchDaemons/com.example.plist` to have `root:wheel 100644` and `lsbom` reports `501:20 100644`
- **THEN** `verctl release asset macos-bundle` exits non-zero naming the mismatched path and stages no output files
