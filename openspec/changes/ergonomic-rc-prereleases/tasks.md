# Tasks: Cut and graduate RC prereleases without editing repository config

## 1. Core fragment and bump model

- [x] 1.1 Add `PrereleaseIntent` (`Tag(Prerelease)`, `Graduate`) to `verctl_core::fragment::PackageBump` and parse `<bump>[!]-<tag>` and `graduate` in `crates/core/src/versioning/fragment.rs`.
  Proof: CI `verify:test` passes unit tests for valid suffixes, `patch!-rc`, `none-rc`, `graduate`, and invalid tag rejections.
- [x] 1.2 Add `bump::current_prerelease` in `crates/core/src/versioning/bump.rs` to extract a counted `<tag>` from an existing manifest prerelease version.
  Proof: CI `verify:test` passes unit tests covering counted prereleases, `0.0.0-*`, stable versions, and malformed prereleases.

## 2. Release planning, replay, and PR lifecycle

- [x] 2.1 Add `prepare::Overrides` and `prepare::plan_with_overrides` in `crates/release/src/versioning/prepare.rs` implementing manifest-carried continuation, fragment intent folding, and CLI/workflow overrides (with multi-package scoping and static-pin refusal on graduation).
  Proof: CI `verify:test` passes unit and integration tests for entering, advancing, switching tags, graduating, multi-package scoping, and conflict errors.
- [x] 2.2 Handle empty-summary `graduate` and `none-<tag>` fragments cleanly in `crates/release/src/versioning/release.rs` and `crates/release/src/versioning/release/pr.rs`.
  Proof: CI `verify:test` passes changelog rollup tests for empty-body and non-empty-body `graduate` fragments.
- [x] 2.3 Add `body` to `github::ExistingPr` in `crates/github/src/pulls.rs`, append the `<!-- verctl:graduate:... -->` marker in `crates/release/src/versioning/release/pr.rs` for fragment-free graduation PRs, and preserve such open PRs in `close_stale_pr_for` while named packages remain prereleases.
  Proof: CI `verify:test` passes PR lifecycle tests verifying graduation PR preservation on unrelated commits and superseding on new fragments.
- [x] 2.4 Update `crates/release/src/checks/content.rs` to infer only the target prerelease mode from HEAD manifests for config-unpinned packages and replay every version, changelog, pin, template, and lockfile byte-for-byte.
  Proof: CI `verify:test` passes `check versions` replay tests for `--prerelease`, `--graduate`, and rejection of forged numeric bumps or downgraded tags.

## 3. CLI, workflow, docs, and tests

- [x] 3.1 Add `--prerelease`, `--graduate`, and `--package` to `VersionArgs` in `crates/cli/src/cli.rs` and wire them in `crates/cli/src/commands/version.rs`.
  Proof: CI `verify:test` passes CLI flag parsing, env-var binding, and end-to-end `ver version` tests.
- [x] 3.2 Add `prerelease`, `graduate`, and `packages` inputs to `.github/workflows/release.yml` and wire `workflow_dispatch` inputs in `.github/workflows/self-release.yml`.
  Proof: `mise run check:repo` passes `lint:workflows` and `lint:workflow-policy`.
- [x] 3.3 Update `crates/cli/tests/it/candidates.rs`, `crates/cli/tests/it/bump.rs`, operator templates and committed renders (`skills/verctl/SKILL.md`, `crates/cli/src/instructions.md`), `.changeset/`, and `tasks.yaml`.
  Proof: `mise run check:repo`, `mise run format`, and CI `verify` shards (including `operator_docs`) all pass.
