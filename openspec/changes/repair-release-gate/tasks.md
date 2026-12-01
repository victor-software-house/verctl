# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Release gate repair support

- [ ] 1.1 Add `REPAIR_LABEL`, `Gate::Repairing`, and the non-package diff guard in `verctl-release/src/gate.rs` with unit tests for allowed release-plumbing paths and disallowed package/fragment paths.
  Verify: PR CI `verify` passes `verctl-release` unit tests.
- [ ] 1.2 Update `Gate::failures()` and `Gate::notices()` to name `verctl: repair-release` alongside `verctl: bypass-gate`.
  Verify: PR CI `verify` passes `gate` unit and integration tests.

## 2. Integration tests and operator surfaces

- [ ] 2.1 Add CLI integration tests in `verctl/tests/it/gate.rs` for repair-labelled pull requests (plumbing-only passes, merge-group passes, package edit fails naming path, missing owner still fails).
  Verify: PR CI `verify` passes `verctl/tests/it/gate.rs`.
- [ ] 2.2 Update `.ctl/operator/instructions.md.jinja`, `verctl/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`, `AGENTS.md`, `README.md`, and add a `patch!` changeset.
  Verify: PR CI `verify`, `operator_docs`, `lint:md`, `lint:prose`, and `Semver` pass.
