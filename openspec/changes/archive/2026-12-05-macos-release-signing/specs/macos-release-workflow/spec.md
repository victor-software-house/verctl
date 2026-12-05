# macOS signing in reusable release workflow

## Purpose

Define matrix signing metadata from `verctl status --github-output` and opt-in `actions/macos-signing` lifecycle steps in `.github/workflows/release.yml`.

## ADDED Requirements

### Requirement: Release plan matrix exposes per-target macos_signing mode

`verctl status --github-output` SHALL include `"macos_signing"` (`"none"`, `"app"`, or `"installer"`) on every `assets` matrix item.

#### Scenario: Mixed Linux and macOS targets emit distinct signing modes

- **WHEN** `.ctl/ver.yaml` declares `linux-x64: {}`, `darwin-arm64: {macos_signing: app}`, and `macos-pkg: {os: darwin, arch: arm64, format: raw, file: build/App.pkg, macos_signing: installer}`
- **THEN** `verctl status --github-output` writes `macos_signing: "none"` for `linux-x64`, `"app"` for `darwin-arm64`, and `"installer"` for `macos-pkg`

### Requirement: Reusable release workflow accepts macOS signing inputs and secrets

[`.github/workflows/release.yml`][release-yml] SHALL accept optional `assets-environment`, `macos-signing-workload-id`, and `macos-signing-environment-id` inputs plus optional `macos-signing-integration-key` and `macos-provisioning-profile` secrets.

#### Scenario: Signed macOS asset leg runs in the declared signing environment

- **WHEN** a caller invokes `.github/workflows/release.yml` with `assets-environment: release` and a matrix item has `macos_signing: "installer"`
- **THEN** the `assets` job runs in environment `release` and passes `MACOS_PROVISIONING_PROFILE` to the build step

### Requirement: Reusable release workflow manages the temporary macOS keychain

For matrix items where `matrix.macos_signing != 'none'`, the `assets` job SHALL load credentials via pinned `victor-software-house/actions/macos-signing` (passing `installer: true` when `macos_signing == 'installer'`) and SHALL run `macos-signing/delete` under `if: always()`.

#### Scenario: Temporary keychain is removed even when build fails

- **WHEN** a matrix item has `macos_signing: "app"` and the build step exits non-zero
- **THEN** `victor-software-house/actions/macos-signing/delete` still runs and deletes the temporary keychain

#### Scenario: Linux asset leg skips signing environment and keychain steps

- **WHEN** a matrix item has `macos_signing: "none"`
- **THEN** the `assets` job runs without `environment: release` and skips both `macos-signing` and `macos-signing/delete`

[release-yml]: ../../../../../../.github/workflows/release.yml
