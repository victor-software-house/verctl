## MODIFIED Requirements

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

## ADDED Requirements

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
