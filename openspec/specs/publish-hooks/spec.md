# publish-hooks Specification

## Purpose

How `.ctl/ver.yaml` declares repository-owned `publish.before` and `publish.after` commands around registry uploads.

## Requirements

### Requirement: publish.before gates registry uploads

When `publish.before` is declared in `.ctl/ver.yaml` and `verctl release` has at least one registry upload, `release` SHALL run `publish.before` once in the repository root.
It SHALL run after HEAD and release proofs pass, and before creating draft Releases or starting the first publisher argv.
A non-zero exit SHALL stop the run with no draft created and no package published.

#### Scenario: Failing pre-publish hook stops the release

- **WHEN** `.ctl/ver.yaml` declares `publish.before: ["./check.sh"]` and `./check.sh` exits 1 during `verctl release`
- **THEN** `verctl release` fails, no publisher argv runs, and no draft Release is created

### Requirement: publish.after runs once after every package publishes

When `publish.after` is declared in `.ctl/ver.yaml`, `verctl release` SHALL run `publish.after` once in the repository root after every registry upload completes with no deferred crates and before finalizing the draft Release into a tag.
A non-zero exit SHALL record a stop comment on the draft Release, leave the tag unpublished for retry, and fail the run.

#### Scenario: Post-publish smoke hook runs once after multiple packages

- **WHEN** `.ctl/ver.yaml` declares two packages (`alpha`, `beta`) and `publish.after: ["./smoke.sh"]` and `verctl release` runs
- **THEN** `./smoke.sh` runs once after both `alpha` and `beta` publish, and finalizing the draft creates the tag once `./smoke.sh` exits zero

#### Scenario: Failing post-publish hook leaves draft unpublished

- **WHEN** `publish.after` exits 1 after uploads finish during `verctl release`
- **THEN** the draft Release keeps a `verctl:stop` record, stays a draft with no tag, and `verctl release` exits non-zero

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
