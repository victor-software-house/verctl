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

For `tar.gz` or `zip` targets with `macos_signing: app`, `verctl release asset <id>` SHALL fail fast if notary env vars are unset when `sign` is omitted.
It SHALL sign with `Developer ID Application` (`--options runtime --timestamp`), run `xcrun notarytool submit --wait --output-format json` and fail unless `status == "Accepted"` (printing `notarytool log <id>` on failure), and always run `codesign --verify --strict` after built-in or custom `sign`.

#### Scenario: Missing notary credentials abort before packing

- **WHEN** `verctl release asset darwin-arm64` runs with `macos_signing: app` while `NOTARY_KEY_PATH` is unset
- **THEN** the command exits non-zero naming `NOTARY_KEY_PATH` and writes no archive

#### Scenario: Custom sign override replaces built-in signing but still verifies

- **WHEN** `assets.darwin-arm64` sets `macos_signing: app` and `sign: [mise, run, macos:sign-binary, "{binary}"]`
- **THEN** `verctl release asset darwin-arm64` runs that argv with `{binary}` expanded and still runs `codesign --verify --strict` before packing

### Requirement: Raw macOS assets always verify signature and Gatekeeper status before staging

After any `sign` step, `verctl release asset <id>` SHALL always verify signed raw macOS assets by extension regardless of `app` vs `installer` mode: `.pkg` via `pkgutil`, `spctl --type install`, and `stapler validate`; `.app.zip` via `ditto -x -k`, `codesign --verify --strict --deep`, `spctl --type execute`, and `stapler validate`; `.mobileconfig` via `security cms -D`.
`Config::load` SHALL reject other raw extensions under non-`none` `macos_signing`.

#### Scenario: Staging rejects an unstapled package

- **WHEN** `assets.macos-pkg` sets `os: darwin`, `arch: arm64`, `format: raw`, `macos_signing: installer`, and `file: build/App.pkg`, and `build/App.pkg` lacks a stapled notarization ticket
- **THEN** `verctl release asset macos-pkg` fails on `xcrun stapler validate` without copying `App.pkg` to the repository root

#### Scenario: Custom sign command cannot bypass bundle verification

- **WHEN** `assets.macos-app` sets `os: darwin`, `arch: arm64`, `format: raw`, `macos_signing: app`, `file: build/App.app.zip`, and a custom `sign` argv that leaves the `.app` unsigned
- **THEN** `verctl release asset macos-app` fails on `codesign --verify --strict --deep` without staging `App.app.zip`

#### Scenario: Unsupported raw extension under macos_signing is rejected

- **WHEN** `assets.macos-bin` sets `os: darwin`, `arch: arm64`, `format: raw`, `macos_signing: app`, and `file: build/tool.dmg`
- **THEN** `Config::load` fails naming `assets.macos-bin.file` as unsupported for signed raw verification
