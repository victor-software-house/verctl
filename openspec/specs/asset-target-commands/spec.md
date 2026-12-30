# asset-target-commands Specification

## Purpose

Per-target step timeouts (`timeout_minutes` and derived `job_timeout_minutes`) and non-credential command environment maps (`env`) for `ver release asset`.

## Requirements

### Requirement: A target sets the limit of its long build steps

`ver release asset` SHALL stop each `prepare`, `build`, `generated` command, and Xcode archive or export of a target after its `timeout_minutes`, and after 15 minutes when the target sets none.
The load SHALL refuse a `timeout_minutes` outside 1 to 80.
Each pending asset row SHALL carry `job_timeout_minutes`, four times the target's limit plus 30, and the `assets` job of `release.yml` SHALL use it as its `timeout-minutes`.

#### Scenario: A target raises its step limit

- **WHEN** `.config/ver.yaml` sets `assets.linux-arm64.timeout_minutes: 30`
- **THEN** `ver release asset linux-arm64` stops its `build` only after 30 minutes
- **AND** `ver status --github-output` writes `"job_timeout_minutes":150` on the `linux-arm64` row of `assets`

#### Scenario: A limit past the hosted job maximum is refused

- **WHEN** `.config/ver.yaml` sets `assets.linux-x64.timeout_minutes: 81`
- **THEN** `ver check` fails with `timeout_minutes must be from 1 to 80, not 81`

### Requirement: A target sets variables on every command it runs

`ver release asset` SHALL set each variable of a target's `env` on every command it starts for that target, after removing the credential variables.
The load SHALL refuse an `env` name that is not letters, digits and `_`, a name starting with a digit, and a credential variable such as `GITHUB_TOKEN`.

#### Scenario: An Xcode target chooses its Xcode

- **WHEN** `.config/ver.yaml` sets `assets.darwin-arm64.env.DEVELOPER_DIR: /Applications/Xcode_27.2.app/Contents/Developer`
- **THEN** `prepare`, `build`, `xcodebuild`, `pkgbuild`, `notarytool` and `codesign` of `darwin-arm64` run with that `DEVELOPER_DIR`

#### Scenario: A credential name is refused

- **WHEN** `.config/ver.yaml` sets `assets.linux-x64.env.GITHUB_TOKEN: x`
- **THEN** `ver check` fails naming `"GITHUB_TOKEN" is a credential`
