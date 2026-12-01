# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Release gate repair support

- [x] 1.1 Add `REPAIR_LABEL`, `Gate::Repairing`, and the non-package diff guard in `verctl-release/src/gate.rs` with unit tests for allowed release-plumbing paths and disallowed package/fragment paths.
  Shipped in [PR #474][pr-474] ([`a7e4a03d`][commit-474]) and verified by all 201 `verctl-release` unit tests.
- [x] 1.2 Update `Gate::failures()` and `Gate::notices()` to name `verctl: repair-release` alongside `verctl: bypass-gate`.
  Shipped in [PR #474][pr-474] ([`a7e4a03d`][commit-474]).

## 2. Integration tests and operator surfaces

- [x] 2.1 Add CLI integration tests in `verctl/tests/it/gate.rs` for repair-labelled pull requests (plumbing-only passes, merge-group passes, package edit fails naming path, missing owner still fails).
  Shipped in [PR #474][pr-474] ([`a7e4a03d`][commit-474]); all 408 integration tests passed in CI.
- [x] 2.2 Update `.ctl/operator/instructions.md.jinja`, `verctl/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`, `AGENTS.md`, `README.md`, and add a `patch!` changeset.
  Shipped in [PR #474][pr-474] (`.changeset/repair-release-gate.md`); `operator_docs`, `lint:md`, `lint:prose`, and `Semver` passed in CI.

[pr-474]: https://github.com/victor-software-house/verctl/pull/474
[commit-474]: https://github.com/victor-software-house/verctl/commit/a7e4a03db74f313a5819f861d469329bc818f764
