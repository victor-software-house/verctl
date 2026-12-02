## MODIFIED Requirements

### Requirement: `release --new` needs the registry token

Without `VERCTL_REGISTRY_TOKEN`, `verctl release --new` SHALL refuse to run, SHALL name the variable and the workflow secret `registry-token`, and SHALL write nothing.
`--dry-run` SHALL need no registry token and SHALL name the variable in a notice, and it SHALL need `GITHUB_TOKEN` for the reads a release makes.
A release without `--new` or `--stage-missing` SHALL fail the release proof on a crate crates.io lacks.

#### Scenario: No token

- **WHEN** `VERCTL_REGISTRY_TOKEN` is unset and `verctl release --new` runs
- **THEN** it exits non-zero, names `VERCTL_REGISTRY_TOKEN`, and writes nothing

#### Scenario: A dry run

- **WHEN** `VERCTL_REGISTRY_TOKEN` is unset, `GITHUB_TOKEN` is set and `verctl release --dry-run --new` runs
- **THEN** it plans what `verctl release --new` plans, names `VERCTL_REGISTRY_TOKEN` in a notice, and exits zero

## ADDED Requirements

### Requirement: `release --stage-missing` stages the mutable draft Release when crates await bootstrap

With `--stage-missing` (`VERCTL_STAGE_MISSING`) and no `--new`, when only crates missing from crates.io fail the release proof, `verctl release` SHALL stage the mutable draft Release at `HEAD`, upload missing declared assets, publish no crates or tag, report `awaiting-bootstrap`, and exit zero.
Any other proof failure SHALL still exit non-zero and write nothing.

#### Scenario: Missing crates with assets staged in draft

- **WHEN** `demo-core` is missing from crates.io, every other release proof passes, and `verctl release --stage-missing --assets-dir <dir>` runs
- **THEN** it creates or reuses the draft Release at `HEAD`, uploads the declared assets to that draft, publishes no crate, creates no tag, reports `awaiting-bootstrap` naming `demo-core`, and exits zero

#### Scenario: Another proof failure still fails hard

- **WHEN** `demo-core` is missing from crates.io and `demo` lacks a declared owner on crates.io, and `verctl release --stage-missing` runs
- **THEN** it exits non-zero and writes no draft Release
