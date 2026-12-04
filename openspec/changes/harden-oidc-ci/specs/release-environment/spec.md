## ADDED Requirements

### Requirement: crates.io OIDC trusted publishing enables automatically from plan

`verctl status --github-output` SHALL write `crates-io=true` when any package uploads to crates.io and `crates-io=false` otherwise.
`release.yml` SHALL export `crates-io` from `plan`, SHALL default `crates-io-trusted-publishing` to `true`, and SHALL run OIDC when `inputs.crates-io-trusted-publishing` and `needs.plan.outputs.crates-io == 'true'` hold.
When `crates-io` is empty, `publish` SHALL fail naming the caller's `verctl` version.

#### Scenario: Automatic OIDC on a crates.io repository

- **WHEN** a caller omits `crates-io-trusted-publishing` on a repository that publishes a Cargo crate to crates.io
- **THEN** `status --github-output` writes `crates-io=true` and `publish` mints a crates.io OIDC token automatically

#### Scenario: Skipping crates.io OIDC on a non-crates.io repository

- **WHEN** a caller omits `crates-io-trusted-publishing` on a repository with no crates.io uploads
- **THEN** `status --github-output` writes `crates-io=false` and `publish` skips the crates.io OIDC step

### Requirement: Static registry tokens are refused for crates.io in CI and require opt-in elsewhere

`release.yml` SHALL add boolean input `allow-static-registry-token` (default `false`), SHALL always set `VERCTL_STAGE_MISSING: "true"`, and SHALL forward `VERCTL_REGISTRY_TOKEN` only when `allow-static-registry-token` is `true`.
`publish` SHALL fail if `secrets.registry-token` is set on a crates.io repo or without `allow-static-registry-token: true`.
`verctl release` SHALL refuse `VERCTL_REGISTRY_TOKEN` for crates.io in CI before any network call.

#### Scenario: Static crates.io token refused in CI

- **WHEN** `GITHUB_ACTIONS=true` and `VERCTL_REGISTRY_TOKEN` are set and `verctl release` runs on a repository that publishes a crate to crates.io
- **THEN** `verctl release` exits non-zero before any GitHub or registry request and directs the caller to OIDC trusted publishing

#### Scenario: Non-crates.io static token allowed in CI with opt-in

- **WHEN** `GITHUB_ACTIONS=true` and `VERCTL_REGISTRY_TOKEN` are set and `verctl release` runs on a repository with only non-crates.io uploads
- **THEN** `verctl release` proceeds using `VERCTL_REGISTRY_TOKEN` under `--registry-token-env`

## MODIFIED Requirements

### Requirement: The caller maps the token by name

The `publish` job SHALL read a static registry token only from `registry-token` when `allow-static-registry-token: true` is set on a non-crates.io repository, and SHALL NOT read any secret by a computed name.
When `environment` is set, `publish` SHALL receive the environment's value of the mapped `registry-token` secret.

#### Scenario: Token kept in the environment

- **WHEN** a non-crates.io caller passes `environment: release`, `allow-static-registry-token: true`, and maps `registry-token: ${{ secrets.PRIVATE_REGISTRY_TOKEN }}` stored in `release`
- **THEN** `verctl release` runs with the environment's value under `registry-token-env`

#### Scenario: No environment, repository secret present

- **WHEN** a caller passes `secrets: inherit` and no `environment`, and the repository contains `CARGO_REGISTRY_TOKEN`
- **THEN** the `publish` job reads no registry token, as before

#### Scenario: Static token without opt-in fails

- **WHEN** a non-crates.io caller maps `registry-token` and leaves `allow-static-registry-token` unset
- **THEN** the `publish` job fails before running `verctl release` and names `allow-static-registry-token: true`

#### Scenario: Trusted publishing in an environment that contains a token

- **WHEN** a crates.io caller passes `environment: release`, maps no `registry-token`, and the `release` environment has `CARGO_REGISTRY_TOKEN`
- **THEN** the `publish` job publishes with the trusted-publishing token and does not fail the "not both" guard

#### Scenario: A token reached only through secrets: inherit

- **WHEN** a caller passes `environment: release` and `secrets: inherit`, maps no `registry-token`, and the `release` environment has `CARGO_REGISTRY_TOKEN`
- **THEN** the `publish` job reads no registry token

### Requirement: verctl reads the registry token once

`verctl release` SHALL read the token from `VERCTL_REGISTRY_TOKEN` or `VERCTL_TRUSTED_PUBLISHING_TOKEN`, and SHALL fail before any work when both are set.
An invalid `--registry-token-env` or `VERCTL_REGISTRY_TOKEN_ENV` name SHALL exit 2.
`release.yml` SHALL set `VERCTL_TRUSTED_PUBLISHING_TOKEN`, `VERCTL_REGISTRY_TOKEN_ENV`, and gated `VERCTL_REGISTRY_TOKEN` in `env:` and run `verctl release`.

#### Scenario: Both tokens set

- **WHEN** `verctl release` runs with `VERCTL_REGISTRY_TOKEN` and `VERCTL_TRUSTED_PUBLISHING_TOKEN` both set
- **THEN** it fails before reading `.ctl/ver.yaml`, naming both variables and neither token

#### Scenario: A name a shell cannot export

- **WHEN** `verctl release --registry-token-env 1TOKEN` runs, or `VERCTL_REGISTRY_TOKEN_ENV=CARGO-TOKEN verctl release`
- **THEN** it exits 2 and says the value is not a variable name
