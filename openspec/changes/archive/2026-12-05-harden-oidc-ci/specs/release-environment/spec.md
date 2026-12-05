## ADDED Requirements

### Requirement: crates.io OIDC trusted publishing enables automatically from plan

`verctl status --github-output` SHALL write `crates-io=true` when any package uploads to crates.io and `crates-io=false` otherwise.
`release.yml` SHALL export `crates-io` from `plan`, default `crates-io-trusted-publishing` to `true`, and run OIDC with `continue-on-error: true` when both hold so `Publish` can still stage missing crates.
When `steps.plan.outputs.crates-io` is empty, `plan` SHALL fail naming the caller's `verctl` version before any asset or publish job runs.

#### Scenario: Automatic OIDC on a crates.io repository

- **WHEN** a caller omits `crates-io-trusted-publishing` on a repository that publishes a Cargo crate to crates.io
- **THEN** `status --github-output` writes `crates-io=true` and `publish` mints a crates.io OIDC token automatically

#### Scenario: Staging missing crates before any trusted publisher exists

- **WHEN** every planned crates.io crate is missing from crates.io so the OIDC exchange fails
- **THEN** `publish` continues to `verctl release` with `VERCTL_STAGE_MISSING: "true"` and stages the mutable draft Release for local `verctl release bootstrap`

#### Scenario: Skipping crates.io OIDC on a non-crates.io repository

- **WHEN** a caller omits `crates-io-trusted-publishing` on a repository with no crates.io uploads
- **THEN** `status --github-output` writes `crates-io=false` and `publish` skips the crates.io OIDC step

### Requirement: Static registry tokens are refused for crates.io in CI and require opt-in elsewhere

`release.yml` SHALL declare `allow-static-registry-token` (default `false`), set `VERCTL_STAGE_MISSING: "true"`, and pass `VERCTL_ALLOW_STATIC_REGISTRY_TOKEN` and `VERCTL_REGISTRY_TOKEN` to `verctl release`.
In CI, `verctl release` SHALL refuse `VERCTL_REGISTRY_TOKEN` for crates.io even with `--allow-static-registry-token`, and SHALL require `--allow-static-registry-token` for non-crates.io registries before any network call.

#### Scenario: Static crates.io token refused in CI

- **WHEN** `GITHUB_ACTIONS=true` and `VERCTL_REGISTRY_TOKEN` are set and `verctl release` runs on a repository that publishes a crate to crates.io (with or without `--allow-static-registry-token`)
- **THEN** `verctl release` exits non-zero before any GitHub or registry request and directs the caller to OIDC trusted publishing

#### Scenario: Non-crates.io static token allowed in CI only with opt-in

- **WHEN** `GITHUB_ACTIONS=true` and `VERCTL_REGISTRY_TOKEN` are set and `verctl release` runs on a repository with only non-crates.io uploads
- **THEN** `verctl release` fails without `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN=true`), and proceeds under `--registry-token-env` when that opt-in is set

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
- **THEN** `verctl release` fails before any network request and names `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN=true`)

#### Scenario: Trusted publishing in an environment that contains a token

- **WHEN** a crates.io caller passes `environment: release`, maps no `registry-token`, and the `release` environment has `CARGO_REGISTRY_TOKEN`
- **THEN** the `publish` job publishes with the trusted-publishing token and does not fail the "not both" guard

#### Scenario: A token reached only through secrets: inherit

- **WHEN** a caller passes `environment: release` and `secrets: inherit`, maps no `registry-token`, and the `release` environment has `CARGO_REGISTRY_TOKEN`
- **THEN** the `publish` job reads no registry token

### Requirement: verctl reads the registry token once

`verctl release` SHALL read the token from `VERCTL_REGISTRY_TOKEN` or `VERCTL_TRUSTED_PUBLISHING_TOKEN`, and SHALL fail before any work when both are set.
An invalid `--registry-token-env` or `VERCTL_REGISTRY_TOKEN_ENV` name SHALL exit 2.
`release.yml` SHALL set `VERCTL_TRUSTED_PUBLISHING_TOKEN`, `VERCTL_REGISTRY_TOKEN_ENV`, `VERCTL_ALLOW_STATIC_REGISTRY_TOKEN`, and `VERCTL_REGISTRY_TOKEN` in `env:` and run `verctl release`.

#### Scenario: Both tokens set

- **WHEN** `verctl release` runs with `VERCTL_REGISTRY_TOKEN` and `VERCTL_TRUSTED_PUBLISHING_TOKEN` both set
- **THEN** it fails before reading `.ctl/ver.yaml`, naming both variables and neither token

#### Scenario: A name a shell cannot export

- **WHEN** `verctl release --registry-token-env 1TOKEN` runs, or `VERCTL_REGISTRY_TOKEN_ENV=CARGO-TOKEN verctl release`
- **THEN** it exits 2 and says the value is not a variable name
