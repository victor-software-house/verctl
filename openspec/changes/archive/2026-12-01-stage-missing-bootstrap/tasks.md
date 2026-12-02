# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Release proof and draft staging

- [x] 1.1 Add `Proof::missing_crates` and `Proof::only_missing_crates` in `verctl-release/src/registry_check.rs`.
  Verify: PR CI `verify:test` passes `verctl-release` unit tests.
- [x] 1.2 Add `Outcome::AwaitingBootstrap`, `Scope::stage_missing`, `Run::awaiting_bootstrap`, and draft-staging flow in `verctl-release/src/publish.rs`.
  Verify: PR CI `verify:lint` and `verify:test` pass.

## 2. CLI, presentation, GitHub summary, and workflow

- [x] 2.1 Add `--stage-missing` and `--github-output` to `ReleaseOptions`, wire `ReleaseReport` presentation, `$GITHUB_STEP_SUMMARY` Markdown output, and `staged=` GitHub output.
  Verify: PR CI `verify:lint` and `verify:test` pass.
- [x] 2.2 Update `.github/workflows/release.yml` to pass `VERCTL_STAGE_MISSING` and `VERCTL_GITHUB_OUTPUT`, emit a workflow notice on staged drafts, and skip `propose` while awaiting bootstrap.
  Verify: PR CI `Static checks` passes `lint:workflows`, `lint:workflow-policy`, and `policy`.

## 3. Tests, operator surfaces, and changeset

- [x] 3.1 Add integration tests in `verctl/tests/it/first_publish.rs` covering `--stage-missing` (stages draft + uploads assets + exits 0 + writes summary/output; refuses non-missing proof failures; bare `release` still fails).
  Verify: PR CI `verify:test` passes `verctl/tests/it/first_publish.rs`.
- [x] 3.2 Update operator templates, rendered instructions/skill, and add a `patch!` changeset.
  Verify: PR CI `verify / Verify` passes all shards including `operator_docs` and `Publish checks`.
