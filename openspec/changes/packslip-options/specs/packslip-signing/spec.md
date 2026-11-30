## ADDED Requirements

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

### Requirement: The key text stays in its variable

The key text SHALL come from `VERCTL_PACKSLIP_KEY` alone: no flag takes it.
No command the verb starts, such as `gh`, `packslip` or a generated command, SHALL inherit the variable.

#### Scenario: A child never sees the key

- **WHEN** the verb runs with `VERCTL_PACKSLIP_KEY` set
- **THEN** no argv contains the key text, and no command the verb starts has `VERCTL_PACKSLIP_KEY` in its environment

### Requirement: release packslip verifies the bundle it signs

Once `packslip create` has written the bundle, the verb SHALL run `packslip verify` on it.
Keyless, it SHALL require GitHub Actions' issuer and the repository as the source.
With a key, it SHALL require `packslip.pubkey` and accept the missing log entry.
It SHALL then fail, naming the target and the key, when the signed statement lacks a `requires` key that the target's `packslip` table sets.

#### Scenario: A keyless bundle

- **WHEN** the verb signs keyless
- **THEN** the `packslip verify` argv contains `--issuer` with GitHub Actions' issuer and `--source-repository` with the repository, and no `--pubkey`

#### Scenario: A key-signed bundle

- **WHEN** the verb signs with a key and `packslip.pubkey` is set
- **THEN** the `packslip verify` argv contains `--pubkey` with that line and `--allow-unlogged`