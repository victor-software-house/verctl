# release-sign Specification

## Purpose

Update how callers provision `packslip` for signing releases now that `tasks/ver/ver` is retired in favor of direct `packslip:` `[tools]` entries.

## RENAMED Requirements

- FROM: `### Requirement: The served ver task installs packslip`
- TO: `### Requirement: Callers provision packslip directly via mise tools`

## MODIFIED Requirements

### Requirement: Callers provision packslip directly via mise tools

The repository SHALL NOT serve `tasks/ver/ver` or pin `packslip` inside `#MISE tools`.
Instead, callers that sign a packslip SHALL declare `packslip` directly in `mise.toml` `[tools]` (for example with `lazy = true, lazy_bins = ["packslip"]`), so any version can be overridden freely and `mise.lock` records only the active locked version with its checksum and signer.

#### Scenario: A locked caller moves its verctl pin

- **WHEN** a caller with `locked = true` declares `packslip` in `mise.toml` `[tools]` with `lazy = true, lazy_bins = ["packslip"]` and runs `mise lock`
- **THEN** `mise.lock` lists that single `packslip` version with backend `packslip:packslip.dev` and signer `sigstore-oidc:https://github.com/jdx/packslip/.github/workflows/release.yml`
