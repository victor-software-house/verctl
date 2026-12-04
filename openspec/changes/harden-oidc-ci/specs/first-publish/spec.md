## MODIFIED Requirements

### Requirement: `release --new` creates the crates the registry lacks

`verctl release --new` (`VERCTL_NEW`) SHALL let a local release create each crate crates.io lacks with `VERCTL_REGISTRY_TOKEN` at the version the default branch holds.
Every other upload SHALL use `VERCTL_TRUSTED_PUBLISHING_TOKEN` when set, and the registry token otherwise.
`verctl release --new` and `verctl release bootstrap` SHALL fail in CI (`GITHUB_ACTIONS=true` or truthy `CI`) before any network call.

#### Scenario: A new crate

- **WHEN** `shrub-process` is at `0.7.0` on `main`, crates.io lacks it and lists the workspace's other crates, and local `verctl release --new` runs with `VERCTL_REGISTRY_TOKEN` and `VERCTL_TRUSTED_PUBLISHING_TOKEN` set
- **THEN** it uploads `shrub-process` `0.7.0` with the registry token and no other crate
- **AND** it creates no tag of its own, because the draft Release's publish creates `v0.7.0` for the whole group

#### Scenario: A crate the registry lists

- **WHEN** crates.io lists `core` `0.7.0` and lacks `shrub-process`, and local `verctl release --new` runs
- **THEN** it uploads only `shrub-process`

#### Scenario: A standalone package

- **WHEN** standalone package `demo` is at `0.0.0` on `main`, crates.io lacks it, and local `verctl release --new` runs
- **THEN** it uploads `demo` `0.0.0`, and the draft Release's publish creates tag `v0.0.0`

#### Scenario: Refusing `--new` and `bootstrap` in CI

- **WHEN** `CI=true` or `GITHUB_ACTIONS=true` is set and `verctl release --new` or `verctl release bootstrap` runs
- **THEN** it exits non-zero before any network call or upload and directs the operator to run `verctl release bootstrap` locally

### Requirement: `release --new` needs the registry token

Without `VERCTL_REGISTRY_TOKEN`, local `verctl release --new` SHALL refuse to run, SHALL name `VERCTL_REGISTRY_TOKEN` and local `verctl release bootstrap`, and SHALL write nothing.
`--dry-run` outside CI SHALL need no registry token, SHALL name the variable in a notice, and SHALL need `GITHUB_TOKEN`.
A release without `--new` or `--stage-missing` SHALL fail the release proof on a missing crate.

#### Scenario: No token

- **WHEN** `VERCTL_REGISTRY_TOKEN` is unset outside CI and `verctl release --new` runs
- **THEN** it exits non-zero, names `VERCTL_REGISTRY_TOKEN` and `verctl release bootstrap`, and writes nothing

#### Scenario: A dry run

- **WHEN** `VERCTL_REGISTRY_TOKEN` is unset, `GITHUB_TOKEN` is set outside CI, and `verctl release --dry-run --new` runs
- **THEN** it plans what `verctl release --new` plans, names `VERCTL_REGISTRY_TOKEN` in a notice, and exits zero
