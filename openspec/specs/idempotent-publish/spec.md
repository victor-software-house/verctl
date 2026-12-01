# idempotent-publish Specification

## Purpose

When a release run publishes: only at a version commit, and only the packages released there.
A complete release publishes nothing, so a rerun is safe.

## Requirements

### Requirement: A complete release is nothing to release

With assets on, the declared assets count toward completeness; with
`--skip-assets` (`VERCTL_SKIP_ASSETS=true`) they do not.
A package's release is complete when its registry entry, tag, Release, and
counted assets exist for its version at HEAD.
When every package's release is complete, `verctl publish` and
`verctl publish --plan` SHALL report `nothing to release`, run no publisher,
create nothing, and exit zero.
The JSON report SHALL carry `"outcome": "nothing-to-release"`.

#### Scenario: A push after a finished release

- **WHEN** `demo@0.4.6` is on crates.io, tag `v0.4.6` and its Release exist with both declared assets, and `verctl publish --format json` runs
- **THEN** it exits zero with `"outcome": "nothing-to-release"`

#### Scenario: Assets turned off

- **WHEN** `.ctl/ver.yaml` declares assets for `demo`, none was ever uploaded, `demo@0.4.6` is on crates.io with its tag and Release, and `VERCTL_SKIP_ASSETS=true`
- **THEN** `verctl publish --plan` reports `nothing to release`

#### Scenario: The tag sits on a later commit at the same version

- **WHEN** commit `A` set `demo` to `0.4.6`, a publish rerun at the later commit `B` (no version change) created tag `v0.4.6` there, and `demo@0.4.6` is on crates.io with its Release
- **THEN** `verctl publish --plan` treats `B` as the release commit and reports `nothing to release`

#### Scenario: The tag sits on a commit at another version

- **WHEN** tag `v0.4.6` names a commit where `demo` is `0.4.5`
- **THEN** `verctl publish --plan` exits non-zero and names the tag, that commit, and the version commit

#### Scenario: Only an asset is missing

- **WHEN** the release of `demo@0.4.6` lacks only its `darwin-arm64` asset
- **THEN** `verctl publish --plan` reports the version commit as pending, `verctl assets` plans only `darwin-arm64`, and `verctl publish` at that commit reports the publish, tag, and Release as `already`

### Requirement: A release is checked for the assets declared at the version commit

verctl SHALL check a release for an asset target only when `.ctl/ver.yaml` declares it both at HEAD and at the release's version commit.
verctl SHALL check a release whose version commit has no `.ctl/ver.yaml` for no asset.
`verctl publish --plan` and `verctl status` SHALL read the config at a version commit only when the release lacks a target that HEAD declares.

#### Scenario: A target added after a release

- **WHEN** commit `A` set `demo` to `0.0.1` with `assets.targets` containing `linux-x64`, the Release `v0.0.1` contains the `linux-x64` tarball, and a later commit adds `darwin-arm64`
- **THEN** `verctl publish --plan` reports `nothing to release` for `demo@0.0.1`

#### Scenario: A target the release commit declared

- **WHEN** commit `A` set `demo` to `0.0.1` with `linux-x64` and `darwin-arm64`, and the Release `v0.0.1` contains only the `linux-x64` tarball
- **THEN** `verctl publish --plan` reports commit `A` as pending, and `verctl assets` plans only `darwin-arm64`

### Requirement: A release acts on every incomplete version HEAD has

`verctl release` SHALL publish, tag, and release, from HEAD, every package version HEAD's manifests hold whose release is incomplete.
It SHALL leave out a version that HEAD's manifests no longer hold, and name no older commit in its plan.

#### Scenario: Two packages bumped at different commits

- **WHEN** commit `A` set `core` to `0.3.1`, later commit `C` set `app` to `0.2.1`, neither is published, and `verctl release` runs at `C`
- **THEN** it publishes, tags, and releases `core@0.3.1` and `app@0.2.1` from `C`

#### Scenario: The plan names HEAD only

- **WHEN** the same history, and `verctl status --github-output "$GITHUB_OUTPUT"` runs at `C`
- **THEN** it writes `commits=["<C>"]` and `pending=true` to `$GITHUB_OUTPUT`

#### Scenario: A version HEAD no longer has

- **WHEN** commit `A` set `core` to `0.3.1`, later commit `C` set it to `0.4.0`, neither is published, and `verctl release` runs at `C`
- **THEN** it publishes `core@0.4.0` only, and `core@0.3.1` stays unpublished

#### Scenario: HEAD moved past the version commit

- **WHEN** commit `A` set `demo` to `0.4.6`, commit `B` followed without touching `Cargo.toml`, crates.io lacks `0.4.6`, and `verctl release` runs at `B`
- **THEN** it publishes `demo@0.4.6` from `B`

### Requirement: A run releases HEAD's versions only, from HEAD

A release run SHALL release the versions HEAD's manifests hold, from HEAD.
`verctl status` SHALL list HEAD's incomplete releases only.
The reusable `release.yml` SHALL check out no commit other than the one that triggered it.

#### Scenario: Status lists HEAD's versions

- **WHEN** commit `A` set `core` to `0.3.1` and was never released, a later commit `C` set `core` to `0.4.0`, HEAD is `C`, and `verctl status` runs
- **THEN** it lists `core@0.4.0` and does not list `core@0.3.1`

#### Scenario: The workflow checks out one commit

- **WHEN** `release.yml` runs on a push to `main`
- **THEN** every `actions/checkout` step in it checks out `github.sha` and no job checks out another ref
