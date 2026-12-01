# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. GitHub and release support

- [ ] 1.1 Add `verctl_github::close_pr` with a wiremock unit test verifying the comment POST and closed PATCH.
  Verify: PR CI `verify` passes `verctl-github` unit tests.
- [ ] 1.2 Add `verctl_release::release::close_stale_pr` that checks for an open `verctl/release/<base>` PR, formats the comment with the base branch and `HEAD` SHA, and calls `verctl_github::close_pr`.
  Verify: PR CI `verify` passes `verctl-release` and `verctl` integration tests.

## 2. CLI wiring, presentation, and tests

- [ ] 2.1 Wire `close_stale_pr` into `version_report` when no fragments are pending, `--pr` is set, not `--dry-run`, and a token is set; add `closed_pr` to `VersionReport` and `Present`.
  Verify: PR CI `verify` passes `verctl` unit and integration tests.
- [ ] 2.2 Add end-to-end CLI integration tests covering (a) closing a stale open Version PR with a comment naming `HEAD`, and (b) returning `no-op` when no Version PR is open.
  Verify: PR CI `verify` passes `verctl/tests/it/release.rs`.

## 3. Operator surfaces and changeset

- [ ] 3.1 Update `.ctl/operator/instructions.md.jinja`, `.ctl/templates/SKILL.md.jinja`, `verctl/src/instructions.md`, `skills/verctl/SKILL.md`, and `AGENTS.md`, and add a `patch` changeset.
  Verify: PR CI `verify` passes `operator_docs`, `lint:md`, `lint:prose`, and `fragments`.
