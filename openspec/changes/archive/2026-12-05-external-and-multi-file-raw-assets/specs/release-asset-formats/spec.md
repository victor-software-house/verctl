## ADDED Requirements

### Requirement: Reusable release workflow accepts external asset artifacts

[`.github/workflows/release.yml`][release-yml] SHALL expose `pending` as a `workflow_call` output and SHALL accept an optional `external-assets-artifact` input.
When `external-assets-artifact` is non-empty, `publish` SHALL download that artifact into the assets directory and pass `VERCTL_ASSETS_DIR` to `verctl release` even when no internal `assets` matrix job ran.

#### Scenario: External build hands off assets to release.yml publish

- **WHEN** a caller builds external assets in its own job, uploads artifact `macos-release`, and calls `.github/workflows/release.yml` with `external-assets-artifact: macos-release`
- **THEN** `publish` downloads `macos-release` into the assets directory and `verctl release` uploads every declared external file to the draft before publishing

#### Scenario: Empty external-assets-artifact leaves publish unchanged

- **WHEN** a caller invokes `.github/workflows/release.yml` without `external-assets-artifact`
- **THEN** `publish` skips external artifact download and behaves as before

### Requirement: Raw targets may declare multiple output files from one build

A `format: raw` target with `external: false` SHALL accept `outputs` as a non-empty list of `{file, name?}` entries in place of `file` and `name`.
`Config::load` SHALL reject `outputs` on non-`raw` targets, on `external: true` targets, beside `file` or `name`, or when any two resolved filenames clash.

#### Scenario: Multi-file raw macOS bundle target

- **WHEN** `.ctl/ver.yaml` declares `assets.macos-bundle` with `format: raw` and `outputs` listing `build/app.pkg`, `build/App.app.zip`, and `build/app.mobileconfig`
- **THEN** `verctl status --github-output` lists all three filenames in `declared` with one matrix leg for `macos-bundle`, and `verctl release asset macos-bundle` runs `build` once and stages all three files

#### Scenario: Setting both file and outputs fails load

- **WHEN** `.ctl/ver.yaml` sets both `file` and `outputs` on `assets.macos-bundle`
- **THEN** `Config::load` fails naming `assets.macos-bundle.outputs` and `file`

### Requirement: Assets may declare standalone build provenance attestation

`assets.attest` SHALL accept `true`, `link`, or `false` to attest declared release assets in [`.github/workflows/release.yml`][release-yml] without requiring `packslip`.
`Config::load` SHALL reject `assets.attest` when no asset targets are declared or when it conflicts with `packslip.attest`.
`packslip::declared` SHALL expand every output of a multi-file `raw` target so `packslip` links and signs all outputs cleanly.

#### Scenario: Raw release attests assets without packslip

- **WHEN** `.ctl/ver.yaml` sets `assets.attest: true` with a multi-file `raw` target and no `packslip` section
- **THEN** `verctl status --github-output` writes `assets-attest=true` and `packslip-attest=`, and `publish` runs `actions/attest-build-provenance` without signing a packslip

[release-yml]: ../../../../../../.github/workflows/release.yml
