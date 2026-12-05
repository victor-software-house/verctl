## MODIFIED Requirements

### Requirement: Hooks receive the resolved package set without credentials

`verctl release` SHALL pass `VERCTL_PUBLISH_PACKAGES` to `publish.before` and `publish.after` as a JSON array with `name`, `version`, `path`, and `publisher`, with GitHub and registry credentials stripped.
Neither hook SHALL run under `--dry-run`, `--releases-only`, or draft-only `--stage-missing` staging.
When `--stage-missing` uploads eligible OIDC prerequisites, `publish.before` SHALL run before drafts and uploads start, and `publish.after` SHALL NOT run.

#### Scenario: Hooks read VERCTL_PUBLISH_PACKAGES with no secrets

- **WHEN** `verctl release` runs `publish.before` and `publish.after` with `GITHUB_TOKEN`, `VERCTL_REGISTRY_TOKEN`, and `VERCTL_OWNER_TOKEN` set in the parent environment
- **THEN** each hook reads the resolved packages from `VERCTL_PUBLISH_PACKAGES` and sees none of those three credential variables

#### Scenario: Dry run runs no publish hook

- **WHEN** `verctl release --dry-run` runs on a config with `publish.before` and `publish.after`
- **THEN** neither hook starts

#### Scenario: Staging OIDC prerequisite uploads runs `publish.before` only

- **WHEN** `verctl release --stage-missing` runs with `VERCTL_TRUSTED_PUBLISHING_TOKEN` set and at least one eligible existing crates.io prerequisite crate to upload
- **THEN** `publish.before` runs before drafts or uploads start, and `publish.after` does not run
