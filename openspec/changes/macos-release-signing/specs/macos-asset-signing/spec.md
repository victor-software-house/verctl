# macOS Developer ID asset signing and verification

## Purpose

Define declarative `macos_signing`, `info_plist`, and `sign` fields on `assets.<id>` targets, built-in Developer ID signing and notarization for macOS archives, and post-build `.pkg` verification in `verctl`.

## ADDED Requirements

### Requirement: Asset targets declare macOS signing mode and validate platform

An `assets.<id>` target SHALL accept `macos_signing` with values `none` (default), `app`, or `installer`, optional `info_plist` (repository-relative path), and optional `sign` (non-empty argv).
`Config::load` SHALL reject non-`none` `macos_signing` on non-macOS targets, SHALL reject `info_plist` when `macos_signing` is `none` or `format` is `raw`, and SHALL reject `sign` when `macos_signing` is `none`.

#### Scenario: Signed macOS CLI target loads cleanly

- **WHEN** `.ctl/ver.yaml` declares `assets.darwin-arm64: {macos_signing: app, info_plist: packaging/Info.plist}`
- **THEN** `Config::load` resolves `macos_signing` to `app` and validates `packaging/Info.plist` inside the repository

#### Scenario: macos_signing rejected on Linux target

- **WHEN** `.ctl/ver.yaml` declares `assets.linux-x64: {macos_signing: app}`
- **THEN** `Config::load` fails naming `assets.linux-x64.macos_signing` as valid only for macOS targets

### Requirement: Archive asset builds sign and notarize macOS executables with no ad-hoc fallback

For `format: tar.gz` or `zip` with `macos_signing: app` and no custom `sign` argv, `verctl release asset <id>` SHALL fail fast if `NOTARY_KEY_PATH`, `NOTARY_KEY_ID`, or `NOTARY_ISSUER_ID` is unset.
It SHALL sign each executable with `codesign --force --options runtime --timestamp --sign "Developer ID Application"`, notarize via `xcrun notarytool submit --wait`, verify `codesign --verify --strict`, and never fall back to ad-hoc signing.

#### Scenario: Missing notary credentials abort before packing

- **WHEN** `verctl release asset darwin-arm64` runs with `macos_signing: app` while `NOTARY_KEY_PATH` is unset
- **THEN** the command exits non-zero naming `NOTARY_KEY_PATH` and writes no archive

#### Scenario: Custom sign override replaces built-in signing

- **WHEN** `assets.darwin-arm64` sets `macos_signing: app` and `sign: [mise, run, macos:sign-binary, "{binary}"]`
- **THEN** `verctl release asset darwin-arm64` runs that argv with `{binary}` expanded before packing the archive

### Requirement: Raw pkg targets verify signature, Gatekeeper assessment, and stapled ticket

For `format: raw` with `macos_signing: installer` and a `.pkg` output path, `verctl release asset <id>` SHALL verify the built file with `pkgutil --check-signature`, `spctl --assess -vv --type install`, and `xcrun stapler validate` before staging it, unless overridden by `sign`.

#### Scenario: Staging rejects an unstapled package

- **WHEN** `assets.macos-pkg` sets `format: raw`, `macos_signing: installer`, and `file: build/App.pkg`, and `build/App.pkg` lacks a stapled notarization ticket
- **THEN** `verctl release asset macos-pkg` fails on `xcrun stapler validate` without copying `App.pkg` to the repository root
