## REMOVED Requirements

### Requirement: The version step is the version command

**Reason**: Replaced by `ver bump` so the subcommand is an unambiguous verb with no backwards-compatibility alias.
**Migration**: Replace `ver version` with `ver bump` in local scripts, actions, and workflows.

## ADDED Requirements

### Requirement: The version step is the bump command

`ver bump` SHALL apply fragment bumps.
It SHALL take every flag and `VERCTL_*` environment variable the version step took, and its JSON report SHALL keep the same schema including `after`.

#### Scenario: A dry run in JSON

- **WHEN** `.changeset/fix.md` names `demo: patch` and `ver bump --dry-run --format json` runs
- **THEN** the report has an `after` array and no `next` field

## MODIFIED Requirements

### Requirement: An old verb is an unknown command

`ver version`, `prepare`, `pin`, `publish`, and `assets` SHALL fail as unknown commands, and `ver release --plan` SHALL fail as an unknown flag.
`ver` SHALL keep no hidden command or flag for them.

#### Scenario: The old version verb

- **WHEN** `ver version --dry-run` runs
- **THEN** it exits 2 with clap's unrecognized subcommand error, and reads no config

#### Scenario: The old publish verb

- **WHEN** `ver publish --dry-run` runs
- **THEN** it exits 2 with clap's unrecognized subcommand error, and reads no config

#### Scenario: The old plan flag

- **WHEN** `ver release --plan` runs
- **THEN** it exits 2 with clap's unexpected argument error

#### Scenario: Help

- **WHEN** `ver --help` runs
- **THEN** its output and usage spec list `bump` and list none of `version`, `prepare`, `pin`, `publish`, or `assets`
