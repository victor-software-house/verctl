## ADDED Requirements

### Requirement: release sign signs with the key from VERCTL_PACKSLIP_KEY

`verctl release sign` SHALL take `--manifest`, `--tag`, `--release-version`, `--commit`, `--uploaded` and `--assets-dir`, each bound to its `VERCTL_*` variable.
It SHALL read the key text from `VERCTL_PACKSLIP_KEY` alone, and no command it starts SHALL inherit that variable.
It SHALL download the `--uploaded` tarballs from the draft and run `packslip create --key <file> --no-log` over them and the `.tar.gz` files in `--assets-dir`, writing `packslip.sigstore.json` there.

#### Scenario: The plan's values in the environment

- **WHEN** `VERCTL_MANIFEST=.ctl/packslip.toml`, `VERCTL_TAG=v1.2.0`, `VERCTL_RELEASE_VERSION=1.2.0`, `VERCTL_UPLOADED="a.tar.gz b.tar.gz"` and `VERCTL_PACKSLIP_KEY` are set
- **THEN** `verctl release sign` downloads `a.tar.gz` and `b.tar.gz` and passes `--key`, `--no-log`, `--version 1.2.0`, `--tag v1.2.0` and one `--provenance` per tarball to `packslip create`

#### Scenario: No key

- **WHEN** `VERCTL_PACKSLIP_KEY` is unset
- **THEN** `verctl release sign` fails with `VERCTL_PACKSLIP_KEY is unset` before any request to GitHub

#### Scenario: No packslip

- **WHEN** no directory on `PATH` contains an executable `packslip`
- **THEN** `verctl release sign` fails with `packslip is not on PATH` and names `mise run ver`

### Requirement: release sign leaves no key file

`release sign` SHALL write the key to a file of mode `0600` in a temporary directory, under `RUNNER_TEMP` when that is set.
It SHALL remove that directory on every return path, success or error.

#### Scenario: The key file is removed after a failure

- **WHEN** `packslip create` exits non-zero
- **THEN** `release sign` fails, and its temporary directory and the key file in it no longer exist

### Requirement: The served ver task installs packslip

The served `ver` task SHALL list `packslip = "1.11.5"` in its `#MISE tools`, so `mise run ver` puts packslip on `PATH` through mise's `packslip:` backend.
A caller's `mise lock` SHALL then record packslip with its checksum and signer, and no job SHALL switch locking off.

#### Scenario: A locked caller moves its verctl pin

- **WHEN** a caller with `locked = true` moves its verctl pin and `ver` include to this release and runs `mise lock`
- **THEN** its `mise.lock` lists `packslip` with backend `packslip:packslip.dev` and signer `sigstore-oidc:https://github.com/jdx/packslip/.github/workflows/release.yml`
