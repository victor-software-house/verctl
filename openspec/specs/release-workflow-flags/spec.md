# release-workflow-flags Specification

## Purpose

How `--min-version`, `status --github-output`, and `release asset --prebuilt-self` support one-command workflow steps.

## Requirements

### Requirement: A minimum verctl version

Every verctl command SHALL take a global `--min-version <VERSION>`.
When the running verctl's version is lower than `<VERSION>` in semver order, the command SHALL fail before it runs, with `verctl <own> is older than <VERSION>, the minimum this release workflow needs: move the verctl pin and the workflow ref together`.

#### Scenario: An older candidate

- **WHEN** verctl `0.8.6-rc.13` runs `verctl status --min-version 0.8.6-rc.14`
- **THEN** it exits non-zero with `verctl 0.8.6-rc.13 is older than 0.8.6-rc.14` and runs no status

#### Scenario: A stable release past a candidate minimum

- **WHEN** verctl `0.8.6` runs `verctl status --min-version 0.8.6-rc.14`
- **THEN** status runs

### Requirement: The plan writes verctl's version

`verctl status --github-output <file>` without `--vendored` SHALL append `verctl-version=<version>`, the running verctl's version.

#### Scenario: The plan job

- **WHEN** verctl `0.8.6-rc.15` runs `verctl status --github-output "$GITHUB_OUTPUT"`
- **THEN** the file contains `verctl-version=0.8.6-rc.15`

### Requirement: release asset packs the running verctl

`verctl release asset <target> --prebuilt-self` (`VERCTL_PREBUILT_SELF`) SHALL pack the running executable as `{bin}`, running neither `prepare` nor `build`, when the target's `triple` is the triple verctl was compiled for.
A target of another triple SHALL compile with its own `prepare` and `build`.
`VERCTL_PREBUILT_SELF=false` SHALL leave it off, and it SHALL conflict with `--vendored`.

#### Scenario: The target of its own triple

- **WHEN** an `x86_64-unknown-linux-gnu` verctl `0.8.6-rc.15` runs `VERCTL_PREBUILT_SELF=true verctl release asset linux-x64` in a repository at `0.8.6-rc.15`
- **THEN** the tarball contains that verctl's bytes as `verctl`

#### Scenario: A musl target

- **WHEN** the same verctl runs `verctl release asset linux-x64-musl --prebuilt-self`
- **THEN** the target compiles with its own `prepare` and `build`

#### Scenario: The variable is false

- **WHEN** `VERCTL_PREBUILT_SELF=false verctl release asset linux-x64` runs
- **THEN** the target compiles

### Requirement: release asset packs only its own version

`release asset --prebuilt-self` SHALL fail, naming both versions, when the version the plan releases differs from the running verctl's.
`--prebuilt` and `--prebuilt-triple` SHALL be unknown arguments.

#### Scenario: Another version

- **WHEN** verctl `0.8.6-rc.15` runs `verctl release asset linux-x64 --prebuilt-self` in a repository at `9.9.9`
- **THEN** it exits non-zero with `--prebuilt-self packs verctl 0.8.6-rc.15, and the release is 9.9.9` and writes no tarball

#### Scenario: The removed flag

- **WHEN** `verctl release asset linux-x64 --prebuilt build/verctl` runs
- **THEN** it exits with a usage error for the unknown argument
