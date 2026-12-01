# release-sign Specification

## Purpose

How the served `ver` mise task provisions `packslip` for signing releases.

## Requirements

### Requirement: The served ver task installs packslip

The served `ver` task SHALL list `packslip = "1.11.5"` in its `#MISE tools`, so `mise run ver` puts packslip on `PATH` through mise's `packslip:` backend.
A caller's `mise lock` SHALL then record packslip with its checksum and signer, and no job SHALL switch locking off.

#### Scenario: A locked caller moves its verctl pin

- **WHEN** a caller with `locked = true` moves its verctl pin and `ver` include to this release and runs `mise lock`
- **THEN** its `mise.lock` lists `packslip` with backend `packslip:packslip.dev` and signer `sigstore-oidc:https://github.com/jdx/packslip/.github/workflows/release.yml`
