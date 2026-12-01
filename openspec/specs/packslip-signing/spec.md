# packslip-signing Specification

## Purpose

How `verctl release packslip` and `actions/packslip` sign packslip bundles keyless through OIDC or with a private key.

## Requirements

### Requirement: release packslip signs keyless or with a key

When `VERCTL_PACKSLIP_KEY` is unset, `verctl release packslip` SHALL run `packslip create` with `--sign oidc`, and SHALL ignore `packslip.pubkey`.
When it is set, the verb SHALL pass the key as a file of mode `0600` in a temporary directory it removes on every return path, with `--key` and `--no-log`.
It SHALL then require `packslip.pubkey`, and fail before any request to GitHub, naming `packslip.pubkey`, when it is unset.

#### Scenario: Keyless

- **WHEN** the verb runs with no `VERCTL_PACKSLIP_KEY`
- **THEN** the argv contains `--sign oidc` and neither `--key` nor `--no-log`

#### Scenario: A key

- **WHEN** the verb runs with `VERCTL_PACKSLIP_KEY` set and `packslip.pubkey` set
- **THEN** the argv contains `--key <file>` and `--no-log`, and the file is gone after the run

#### Scenario: A key and no public key

- **WHEN** the verb runs with `VERCTL_PACKSLIP_KEY` set and `packslip.pubkey` unset
- **THEN** it fails before any request to GitHub and names `packslip.pubkey`

### Requirement: Keyless signing needs the job's OIDC token

When `VERCTL_PACKSLIP_KEY` is unset, the verb SHALL fail before any request to GitHub, naming `ACTIONS_ID_TOKEN_REQUEST_URL` and `ACTIONS_ID_TOKEN_REQUEST_TOKEN`, when either is unset.

#### Scenario: Keyless off GitHub Actions

- **WHEN** the verb runs with no `VERCTL_PACKSLIP_KEY` and `ACTIONS_ID_TOKEN_REQUEST_URL` unset
- **THEN** it fails before any request to GitHub and names `ACTIONS_ID_TOKEN_REQUEST_URL` and `ACTIONS_ID_TOKEN_REQUEST_TOKEN`

### Requirement: The key text stays in its variable

The key text SHALL come from `VERCTL_PACKSLIP_KEY` alone: no flag takes it.
No command the verb starts, such as `gh`, `packslip` or a generated command, SHALL inherit the variable.

#### Scenario: A child never sees the key

- **WHEN** the verb runs with `VERCTL_PACKSLIP_KEY` set
- **THEN** no argv contains the key text, and no command the verb starts has `VERCTL_PACKSLIP_KEY` in its environment

### Requirement: release packslip verifies the bundle it signs

Once `packslip create` has written the bundle, the verb SHALL run `packslip verify` on it.
With a key, it SHALL require `packslip.pubkey` and accept the missing log entry.
It SHALL then fail, naming the target and the key, when the signed statement lacks a `requires` key that the target's `packslip` table sets.

#### Scenario: A key-signed bundle

- **WHEN** the verb signs with a key and `packslip.pubkey` is set
- **THEN** the `packslip verify` argv contains `--pubkey` with that line and `--allow-unlogged`

### Requirement: A keyless bundle must come from the workflow that signs

Keyless, `packslip verify` SHALL require GitHub Actions' issuer and, as the certificate identity, `https://github.com/<job_workflow_ref>` of the job that signs.
The verb SHALL read `job_workflow_ref` from the claims of the job's OIDC token for the audience `sigstore`, which names the reusable workflow when one runs the step and the caller's workflow otherwise, and SHALL never print the token.

#### Scenario: A keyless bundle

- **WHEN** the verb signs keyless and the OIDC token's `job_workflow_ref` is `acme/app/.github/workflows/release.yml@refs/tags/v1.2.0`
- **THEN** the `packslip verify` argv contains `--issuer` with GitHub Actions' issuer and `--identity` with `https://github.com/acme/app/.github/workflows/release.yml@refs/tags/v1.2.0`, and no `--pubkey`

#### Scenario: A reusable workflow signs

- **WHEN** the OIDC token's `job_workflow_ref` names a reusable workflow of another repository
- **THEN** the `--identity` value is that workflow

### Requirement: A keyless bundle is verified under its project

The verb SHALL verify under the project `github.com/<owner>/<repo>` that `packslip create` wrote into the statement, so packslip also requires the certificate's source repository to be that repository.
It SHALL NOT pass `--source-repository`, which packslip refuses beside `--identity`.

#### Scenario: The source repository stays pinned

- **WHEN** the verb signs keyless for `acme/app`
- **THEN** the `packslip create` argv contains `--project github.com/acme/app`, and the `packslip verify` argv contains no `--source-repository`
