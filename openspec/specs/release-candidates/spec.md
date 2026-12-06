# release-candidates Specification

## Purpose

How packages declare prerelease trains, bump candidate versions, rewrite pins, and graduate back to stable releases.

## Requirements

### Requirement: A package starts candidates with `prerelease`

A package in `.config/ver.toml` MAY set `prerelease` to a tag of lowercase ASCII letters as a permanent prerelease channel.
Loading `.config/ver.toml` SHALL fail on any other tag, naming the package and the field.
When `prerelease` is omitted, a stable package SHALL release stable versions unless a fragment or `--prerelease` starts a candidate train, and a manifest already at `<base>-<tag>.<count>` SHALL continue `<tag>` automatically.

#### Scenario: A tag of letters

- **WHEN** `.config/ver.toml` declares package `verctl` with `prerelease: rc`, and `verctl check` runs
- **THEN** the config loads

#### Scenario: A tag with a digit

- **WHEN** `.config/ver.toml` declares package `verctl` with `prerelease: rc1`, and `verctl check` runs
- **THEN** it exits non-zero, naming `verctl`, `prerelease`, and the lowercase letters a tag contains

#### Scenario: Manifest-carried continuation without config

- **WHEN** `Cargo.toml` contains `version = "0.8.0-rc.1"`, `.config/ver.toml` omits `prerelease`, and a fragment contains `verctl: patch`
- **THEN** `verctl version` writes `version = "0.8.0-rc.2"`
- **AND** with no pending fragment `verctl version` makes no change

### Requirement: A Version PR writes a candidate while `prerelease` is set

While a package sets `prerelease`, `verctl version` SHALL write `<base>-<tag>.<count>` for it.
The base SHALL be the current version bumped by the highest pending bump.

A current prerelease SHALL keep its base when the base already reaches that bump:

- a patch always;
- a minor when the patch is 0;
- a major when the minor and patch are 0.

The count SHALL be the current count plus 1 when the base and the tag are unchanged, and 1 otherwise.

#### Scenario: The first candidate of a minor

- **WHEN** `Cargo.toml` contains `version = "0.7.4"`, the package sets `prerelease: rc`, and a fragment contains `verctl: minor`
- **THEN** `verctl version` writes `version = "0.8.0-rc.1"`

#### Scenario: A fix on top of a candidate

- **WHEN** `Cargo.toml` contains `version = "0.8.0-rc.1"`, the package sets `prerelease: rc`, and a fragment contains `verctl: patch`
- **THEN** `verctl version` writes `version = "0.8.0-rc.2"`

#### Scenario: A minor that the base already contains

- **WHEN** `Cargo.toml` contains `version = "0.8.0-rc.2"`, the package sets `prerelease: rc`, and a fragment contains `verctl: minor`
- **THEN** `verctl version` writes `version = "0.8.0-rc.3"`

#### Scenario: A minor above a patch candidate

- **WHEN** `Cargo.toml` contains `version = "1.2.4-rc.1"`, the package sets `prerelease: rc`, and a fragment contains `verctl: minor`
- **THEN** `verctl version` writes `version = "1.3.0-rc.1"`

### Requirement: A candidate version in another shape fails the plan

`verctl version` SHALL fail for a package whose current version has a prerelease that is not `<letters>.<number>`.
The error SHALL name the version and the shape verctl writes.

#### Scenario: A count with no dot

- **WHEN** `Cargo.toml` contains `version = "0.8.0-rc1"`, the package sets `prerelease: rc`, and a fragment contains `verctl: patch`
- **THEN** `verctl version` exits non-zero, naming `0.8.0-rc1` and `0.8.0-rc.2` as the shape it writes
- **AND** `Cargo.toml` is unchanged

### Requirement: A new tag restarts the count

A package whose current version is a prerelease with a tag other than its `prerelease` SHALL be pending with no fragment.
`verctl version` SHALL write the same base with the new tag and count 1.
A new tag that sorts below the current tag SHALL fail the plan, naming both versions.

#### Scenario: From beta to rc

- **WHEN** `Cargo.toml` contains `version = "0.8.0-beta.2"`, the package sets `prerelease: rc`, and no fragment is pending
- **THEN** `verctl version` writes `version = "0.8.0-rc.1"`

#### Scenario: Back from rc to beta

- **WHEN** `Cargo.toml` contains `version = "0.8.0-rc.2"`, the package sets `prerelease: beta`, and no fragment is pending
- **THEN** `verctl version` exits non-zero, naming `0.8.0-rc.2` and `0.8.0-beta.1`

### Requirement: Removing `prerelease` releases the stable version

A package whose current version is a prerelease and whose `.config/ver.toml` omits `prerelease` SHALL graduate to its stable base only when graduated explicitly via `verctl version --graduate` (`VERCTL_GRADUATE`) or a `<package>: graduate` fragment.
`verctl version` SHALL write the base, bumped further only when a pending fragment needs it, and SHALL refuse graduation while `.config/ver.toml` statically pins `prerelease`.

#### Scenario: The stable release with nothing new

- **WHEN** `Cargo.toml` contains `version = "0.8.0-rc.2"`, `.config/ver.toml` omits `prerelease`, no fragment is pending, and `verctl version --graduate` runs
- **THEN** `verctl version` writes `version = "0.8.0"`

#### Scenario: A major that the base does not hold

- **WHEN** `Cargo.toml` contains `version = "1.3.0-rc.2"`, `.config/ver.toml` omits `prerelease`, a fragment contains `verctl: major`, and `verctl version --graduate` runs
- **THEN** `verctl version` writes `version = "2.0.0"`

#### Scenario: Static `prerelease` pin refuses graduation

- **WHEN** `Cargo.toml` contains `version = "0.8.0-rc.2"`, `.config/ver.toml` sets `prerelease: rc`, and `verctl version --graduate` runs
- **THEN** `verctl version` exits non-zero naming `verctl` and the static `prerelease` config key

### Requirement: The stable section lists every candidate's changes

The CHANGELOG section of a stable version that follows candidates SHALL be rendered from two sets of fragments:

- the pending fragments;
- each fragment that a candidate since the last stable release consumed for that package.
`verctl version` SHALL read those fragments from the first-parent history.
The candidate sections SHALL stay in the CHANGELOG.

#### Scenario: Two candidates, then stable

- **WHEN** Version PR `0.8.0-rc.1` consumed `.changeset/new-config.md`, Version PR `0.8.0-rc.2` consumed `.changeset/fix-tag.md`, and the package then omits `prerelease`
- **THEN** `verctl version` prepends `## verctl 0.8.0` with the entries of both fragments
- **AND** `## verctl 0.8.0-rc.2` and `## verctl 0.8.0-rc.1` stay below it

#### Scenario: History too short to read

- **WHEN** the checkout is shallow and does not hold the Version PR commit of `0.8.0-rc.1`
- **THEN** `verctl version` exits non-zero, naming the commit it could not read
- **AND** no manifest or CHANGELOG is changed

### Requirement: A new tag's first candidate lists the earlier candidates' changes

The first candidate under a new tag, with no fragment pending, SHALL be rendered from the fragments each candidate since the last stable release consumed for that package.

#### Scenario: A new tag with no fragment pending

- **WHEN** Version PRs `0.8.0-beta.1` and `0.8.0-beta.2` consumed one fragment each, nothing is pending, and the package sets `prerelease: rc`
- **THEN** `verctl version` prepends `## verctl 0.8.0-rc.1` with the entries of both fragments

### Requirement: A candidate's GitHub Release is a prerelease

For a version with a prerelease, `verctl release` SHALL create the Release with `prerelease: true` and `make_latest: false`.
It SHALL create the Release of a stable version with GitHub's defaults.

#### Scenario: A candidate Release

- **WHEN** `verctl release` publishes `verctl` `0.8.0-rc.1`
- **THEN** it creates Release `v0.8.0-rc.1` with `prerelease: true` and `make_latest: false`

#### Scenario: The stable Release

- **WHEN** `verctl release` publishes `verctl` `0.8.0`
- **THEN** it creates Release `v0.8.0` and sends neither `prerelease` nor `make_latest`, so GitHub's defaults make it the latest

### Requirement: A candidate leaves the npm `latest` tag unmoved

The bun publisher SHALL add `--tag <prerelease tag>` to the upload of a version with a prerelease.
The cargo publisher and a replaced upload command SHALL upload a candidate with their usual argv.

#### Scenario: A bun candidate

- **WHEN** package `web` at `package.json` publishes `1.3.0-rc.1` with the bun publisher
- **THEN** `verctl release --dry-run` lists the upload `bun publish --tolerate-republish --tag rc`

#### Scenario: A cargo candidate

- **WHEN** crate `demo` publishes `0.8.0-rc.1` with the cargo publisher
- **THEN** `verctl release --dry-run` lists the upload `cargo publish` with no tag

### Requirement: Fragments and CLI flags start, switch, and graduate prerelease trains without editing config

A `.changeset/*.md` fragment MAY suffix any bump with `-<tag>` (such as `minor-rc` or `patch!-rc`) or specify `graduate` per package.
`verctl version` SHALL accept `--prerelease <TAG>` (`VERCTL_PRERELEASE`), `--graduate` (`VERCTL_GRADUATE`), and repeatable `--package <NAME>` (`VERCTL_PACKAGE`) to scope transitions in multi-package repositories.

#### Scenario: Breaking fragment enters RC without config edit

- **WHEN** `Cargo.toml` contains `version = "0.7.4"`, `.config/ver.toml` omits `prerelease`, and a fragment contains `verctl: minor-rc`
- **THEN** `verctl version` writes `version = "0.8.0-rc.1"`

#### Scenario: Scoped graduation in a multi-package repository

- **WHEN** `.config/ver.toml` declares `core` at `0.8.0-rc.2` and `cli` at `0.4.0-rc.1` with `prerelease` omitted, and `verctl version --graduate --package core` runs
- **THEN** `verctl version` graduates `core` to `0.8.0` and leaves `cli` at `0.4.0-rc.1`

### Requirement: Version PR replay verifies config-free prerelease transitions deterministically

`verctl check versions` SHALL verify Version PRs that enter, switch, or graduate a prerelease train by inferring only the target prerelease tag mode from HEAD manifests and replaying every numeric version, changelog rollup, pin, served file, and lockfile from the merge-base.
Open graduation Version PRs with no pending fragments SHALL remain open across unrelated default-branch pushes while their packages remain prereleases.

#### Scenario: Replay accepts a valid graduation Version PR

- **WHEN** `main` has `Cargo.toml` at `0.8.0-rc.2` with `.config/ver.toml` omitting `prerelease` and `verctl/release/main` graduates to `0.8.0` via `verctl version --graduate --pr`
- **THEN** `verctl check versions` replays the merge-base tree with graduation inferred and passes

#### Scenario: Replay rejects a forged numeric jump on graduation

- **WHEN** `main` has `Cargo.toml` at `0.8.0-rc.2` with no pending fragments and `verctl/release/main` sets `Cargo.toml` to `0.9.0`
- **THEN** `verctl check versions` fails because replay computes `0.8.0`, not `0.9.0`

### Requirement: Prerelease promotion uses the `promote` verb

`ver bump --promote` (`VERCTL_PROMOTE`), `<pkg>: promote` fragments, and `promote: true` on `release.yml` and `actions/version-pr` SHALL promote prerelease packages back to stable.
`ver bump --graduate` SHALL fail with exit code 2 as an unknown argument, and promotion Version PRs SHALL emit `Promoting prerelease to stable.` and `<!-- verctl:promote:... -->`.

#### Scenario: Promoting a prerelease package via CLI flag

- **WHEN** `demo` is at `0.8.2-rc.1` and `ver bump --promote --no-pr` runs
- **THEN** `demo` bumps to `0.8.2` and `ver bump --graduate` fails with exit code 2
