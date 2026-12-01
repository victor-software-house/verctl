# release-asset-prebuilt Specification

## Purpose

How `release asset --prebuilt-self` packages the running verctl binary for its own target triple.

## Requirements

### Requirement: release asset packs the running verctl

`verctl release asset <target> --prebuilt-self` (`VERCTL_PREBUILT_SELF`) SHALL skip `assets.prepare` and `assets.build` for a target of the running verctl's own triple.
It SHALL pack the running executable as the one entry `{bin}`, mode `0755`.
It SHALL fail, naming the target, for a target that packs `files`, and SHALL conflict with `--vendored`.
`VERCTL_PREBUILT_SELF=false` SHALL leave it off.

#### Scenario: A build that would fail is skipped

- **WHEN** `.ctl/ver.yaml` declares `assets.build: ["false"]` and `linux-x64: {}`, and an `x86_64-unknown-linux-gnu` verctl runs `verctl release asset linux-x64 --prebuilt-self` at its own version
- **THEN** it writes the tarball containing one executable entry `verctl`, and does not run `false`

#### Scenario: A target that packs files

- **WHEN** `.ctl/ver.yaml` declares `assets.dir: out/{triple}` and `assets.files: [verctl, LICENSE]`, and `verctl release asset linux-x64 --prebuilt-self` runs
- **THEN** it exits non-zero with an error naming `linux-x64` and `--prebuilt-self`, and writes no tarball

#### Scenario: A vendored set

- **WHEN** `verctl release asset linux-x64 --prebuilt-self --vendored libexample` runs
- **THEN** it exits with a usage error for the conflict

#### Scenario: The variable is false

- **WHEN** `VERCTL_PREBUILT_SELF=false verctl release asset linux-x64` runs
- **THEN** the target builds as before

### Requirement: The reusable workflow reuses this run's build

When `verctl-artifact` is set, `release.yml` SHALL set `VERCTL_PREBUILT_SELF` to `true` for `release asset`, which runs the downloaded build.
Every run without `verctl-artifact` SHALL set it to `false` and compile as before.

#### Scenario: verctl's own release

- **WHEN** `self-release.yml` runs at the Version PR's merge commit
- **THEN** the glibc `assets` legs run `verctl release asset` with `VERCTL_PREBUILT_SELF=true` and run no `cargo build`

#### Scenario: Another repository

- **WHEN** a caller runs `release.yml` without `verctl-artifact`
- **THEN** each `assets` leg runs with `VERCTL_PREBUILT_SELF=false` and compiles

### Requirement: The default GitHub-hosted Ubuntu machines are 26.04

The default `runner` input of `release.yml` SHALL be `["ubuntu-26.04"]`.
The built-in `linux-x64` target SHALL run on `ubuntu-26.04`.
A `ci` section that declares no job SHALL plan one `verify` on `ubuntu-26.04`.
This repository's `runners.arm64` SHALL be `ubuntu-26.04-arm`.

#### Scenario: Default labels

- **WHEN** `.ctl/ver.yaml` declares `assets: {linux-x64: {}}` and no `ci`
- **THEN** `verctl status --format json` lists `linux-x64` on `ubuntu-26.04` and one `verify` check on `ubuntu-26.04`
