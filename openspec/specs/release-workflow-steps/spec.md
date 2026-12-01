# release-workflow-steps Specification

## Purpose

How the reusable release workflow scopes tools with mise profiles and runs one command per step.

## Requirements

### Requirement: Callers scope tools with mise profiles

The reusable `release.yml` SHALL declare no `mise-ignored-config-paths` input and SHALL NOT set `MISE_IGNORED_CONFIG_PATHS`.
Every job SHALL load the profiles the `mise-env` input names.
A tool that a `prepare.after` task needs SHALL come from a profile `mise-env` names, or from that task's own `tools`.

#### Scenario: A Python stack in a profile

- **WHEN** a caller declares its Python stack in `mise.dev.toml`, passes `mise-env: ci`, and its `prepare.after` task `version:sync` declares `uv` in its own `tools`
- **THEN** no job of the run installs the Python stack from `mise.dev.toml`
- **AND** propose installs `uv` when it runs `version:sync`

#### Scenario: A caller that still passes the input

- **WHEN** a caller passes `mise-ignored-config-paths: mise.toml`
- **THEN** GitHub rejects the call for an undefined input before any job runs

### Requirement: The release profile runs this run's verctl build

With `verctl-artifact` set, each job SHALL download the build into `RUNNER_TEMP/verctl-build` and make it executable in one step.
verctl's `mise.release.toml` SHALL put that folder first on PATH, and its `ver` task SHALL run `verctl` from that folder by full path.

#### Scenario: The plan job of a self-release

- **WHEN** `self-release.yml` passes `mise-env: ci,release` and `verctl-artifact: verctl`, and plan runs `mise run ver status`
- **THEN** the verctl in `RUNNER_TEMP/verctl-build` runs

#### Scenario: A lock outside a runner

- **WHEN** `MISE_ENV=release mise lock` runs with `RUNNER_TEMP` unset
- **THEN** mise reads `mise.release.toml` without a template error

### Requirement: The later jobs run the plan's verctl through mise exec

Without `verctl-artifact`, the `assets` and `publish` jobs SHALL install `packslip:victor-software-house/verctl@<version>` with `mise install --locked`, `<version>` being plan's `verctl-version` output.
They SHALL run `mise exec <tool> -- verctl release asset` and `mise exec <tool> -- verctl release`.

#### Scenario: A consumer publish

- **WHEN** plan reports `verctl-version` `0.8.6-rc.14` and the caller passes no `verctl-artifact`
- **THEN** publish runs `mise install --locked packslip:victor-software-house/verctl@0.8.6-rc.14`, then `mise exec packslip:victor-software-house/verctl@0.8.6-rc.14 -- verctl release`

### Requirement: No token is minted for a first publish without the registry token

When `publish-new` and `crates-io-trusted-publishing` are set and the `registry-token` secret is empty, the `publish` job SHALL skip the trusted-publishing mint, and `verctl release --new` SHALL fail naming the `registry-token` secret.

#### Scenario: publish-new without the secret

- **WHEN** a caller sets `publish-new: true` and `crates-io-trusted-publishing: true` and maps no `registry-token`
- **THEN** the `Get a crates.io token by trusted publishing` step is skipped, and the `Publish` step fails naming `registry-token`

### Requirement: Plan requires a minimum verctl through verctl

The plan job SHALL run `mise run ver status --min-version "${MINIMUM}" --github-output "$GITHUB_OUTPUT"`, with `MINIMUM` set to `0.8.6-rc.14`, and SHALL run no shell version comparison.
Without `verctl-artifact`, the plan job SHALL then run `mise install --locked packslip:victor-software-house/verctl@<version>`, `<version>` being the `verctl-version` that `status` wrote.

#### Scenario: A verctl older than the option

- **WHEN** a caller's pin chooses verctl `0.8.6-rc.13`
- **THEN** Plan fails on clap's unexpected-argument error for `--min-version`, and no asset job runs

#### Scenario: A lock without the packslip entry

- **WHEN** a caller's pin chooses verctl `0.8.6-rc.14` and its `mise.lock` lists no `packslip:victor-software-house/verctl` entry at that version
- **THEN** `Install the planned verctl from the lock` fails with mise's message, and no asset job runs
