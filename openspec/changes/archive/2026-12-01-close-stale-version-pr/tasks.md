# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. GitHub and release support

- [x] 1.1 Add `verctl_github::close_pr` with a wiremock unit test verifying the comment POST and closed PATCH.
  Shipped in [PR #472][pr-472] ([`83a2d3f0`][commit-472]) and verified by [PR #474][pr-474] CI (`verctl-github` unit tests passed).
- [x] 1.2 Add `verctl_release::release::close_stale_pr` that checks for an open `verctl/release/<base>` PR, formats the comment with the base branch and `HEAD` SHA, and calls `verctl_github::close_pr`.
  Shipped in [PR #472][pr-472] and hardened with `git::head_contains_commit` against `ExistingPr.base_sha` in [PR #474][pr-474] ([`a7e4a03d`][commit-474]).

## 2. CLI wiring, presentation, and tests

- [x] 2.1 Wire `close_stale_pr` into `version_report` when no fragments are pending, `--pr` is set, not `--dry-run`, and a token is set; add `closed_pr` to `VersionReport` and `Present`.
  Shipped in [PR #472][pr-472] and extracted to `empty_version_report` in [PR #474][pr-474].
- [x] 2.2 Add end-to-end CLI integration tests covering (a) closing a stale open Version PR with a comment naming `HEAD`, and (b) returning `no-op` when no Version PR is open.
  Shipped in `verctl/tests/it/release.rs` ([PR #472][pr-472], [PR #474][pr-474]); all 408 integration tests passed in CI.

## 3. Operator surfaces and changeset

- [x] 3.1 Update `.ctl/operator/instructions.md.jinja`, `.ctl/templates/SKILL.md.jinja`, `verctl/src/instructions.md`, `skills/verctl/SKILL.md`, and `AGENTS.md`, and add a `patch` changeset.
  Shipped in [PR #472][pr-472] (`.changeset/close-stale-version-pr.md`) and verified by `operator_docs`, `lint:md`, `lint:prose`, and `fragments`.

[pr-472]: https://github.com/victor-software-house/verctl/pull/472
[pr-474]: https://github.com/victor-software-house/verctl/pull/474
[commit-472]: https://github.com/victor-software-house/verctl/commit/83a2d3f0806d224691872a782172f5e87d09bb98
[commit-474]: https://github.com/victor-software-house/verctl/commit/a7e4a03db74f313a5819f861d469329bc818f764
