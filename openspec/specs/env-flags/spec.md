# env-flags Specification

## Purpose

How every verctl option reads its value from a VERCTL environment variable.

## Requirements

### Requirement: Every long option reads a VERCTL variable

verctl SHALL bind every long option of every command to `VERCTL_<LONG>`,
through ctl-core's `env_prefix`. A flag on the command line SHALL win over
its variable, and an empty variable SHALL count as unset.

#### Scenario: JSON from the environment

- **WHEN** `VERCTL_FORMAT=json` is set and a user runs `verctl status`
- **THEN** stdout is one JSON document

#### Scenario: The flag wins

- **WHEN** `VERCTL_FORMAT=json` is set and a user runs `verctl status --format pretty`
- **THEN** stdout is the pretty report, not JSON

#### Scenario: An empty config variable

- **WHEN** `VERCTL_CONFIG` is set to the empty string and a user runs `verctl version --dry-run`
- **THEN** verctl reads `.ctl/ver.yaml`

### Requirement: The actions run the bare verb

The `version-pr`, `publish`, and `asset` actions SHALL pass every setting as
a `VERCTL_*` variable and run `verctl` with no argument built in the shell.
Their `config` input SHALL default to empty.

#### Scenario: A caller that sets nothing

- **WHEN** a workflow uses `actions/publish` with no inputs
- **THEN** the step runs `exec verctl release` with `VERCTL_CONFIG` empty, and verctl reads `.ctl/ver.yaml`

#### Scenario: A dry run

- **WHEN** a workflow uses `actions/version-pr` with `dry-run: true`
- **THEN** the step runs `exec verctl version --pr` with `VERCTL_DRY_RUN=true`, and verctl writes nothing

### Requirement: Hand-typed options carry collision-free short forms

Every verctl option an operator types by hand SHALL have a single-character short form.
No two options on the same command, including inherited global options, SHALL share a short form.
Options meant only for CI workflows through `VERCTL_*` variables SHALL stay long-only.

#### Scenario: Hand-typed options parse in short form

- **WHEN** an operator runs `verctl version -p`, `verctl status -v libfoo -s -N`, `verctl release -s -r -a dist -N -W -B`, `verctl release asset linux-x64 -v libfoo`, `verctl release bootstrap -T`, or `verctl release trust -T`
- **THEN** clap parses each short form identically to its long option with no short-flag collisions

#### Scenario: CI-only options stay long-only

- **WHEN** clap builds `Cli::command()`
- **THEN** `--min-version`, `--github-output`, `--declared-assets`, `--stage-missing`, `--registry-token-env`, `--crates-io-api`, `--crates-io-index`, `--release-wait`, `--prebuilt-self`, and all `release packslip` options carry no short form
