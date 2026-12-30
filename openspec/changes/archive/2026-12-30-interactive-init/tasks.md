# Tasks

## 1. Planning and Spec

- [x] 1.1 Author OpenSpec proposal, design, spec deltas, and task checklist for `interactive-init` (`VER-182`).
- [x] 1.2 Validate the OpenSpec change (`openspec validate interactive-init --strict --no-interactive`) and `mise run specs:budget`.

## 2. Brownfield Inspection and Reconciliation (`crates/release/src/setup/init/`)

- [x] 2.1 Implement read-only repository inspection (`inspect.rs`) covering git root/remote resolution, root manifests (`Cargo.toml`, `package.json`, `pnpm-workspace.yaml`, `pyproject.toml`, `go.mod`, `VERSION`), lockfiles, binaries, internal workspace pins, existing verctl files, and competing tool notices.
- [x] 2.2 Implement deterministic renderers (`render.rs`) for `.config/ver.{toml,yaml,jsonc}` (self-validated via `Config::parse_as`), surgical `toml_edit` `mise.toml` merging, `.github/workflows/release.yml`, `.config/packslip.toml`, and `.changeset/README.md`.
- [x] 2.3 Implement reconciliation planner (`plan.rs`), tailored next steps, dry-run/apply writes, and unit tests (`tests.rs`).

## 3. Shared `ctl-core` Interactive Wizard and CLI (`crates/cli/`)

- [x] 3.1 Wire `ver init` interactive onboarding onto `ctl-core`'s `prompt` feature (`PromptSession`, `Form`, `Select`, `MultiSelect`, `Confirm`, `Input`, and embedded `Document` cards) with `Shift+Tab` back navigation, inline validation, and deterministic `PromptSession::with_io` tests.
- [x] 3.2 Add `crates/cli/build.rs` to capture CI build commit SHA (`VERCTL_BUILD_SHA` / `GITHUB_SHA`) for workflow ref pinning.
- [x] 3.3 Wire `ver init` CLI flags (`crates/cli/src/cli/init.rs`), interactive/non-interactive handler (`crates/cli/src/commands/init.rs`), `InitReport` presentation (`crates/cli/src/presentation/init.rs`), and integration tests (`crates/cli/tests/it/init.rs`).

## 4. Bundle Contract, Verification, and Delivery

- [x] 4.1 Update `instructions.md.jinja`, `SKILL.md.jinja`, `README.md`, `AGENTS.md`, and add `.changeset/ver-init-interactive-onboarding.md`.
- [x] 4.2 Run zero-compile repository checks (`mise run check:repo`, `git diff --check`) and fix every finding.
- [x] 4.3 Commit, push `feat/ver-182-interactive-init`, open PR, and verify CI + Kody review pass cleanly.
  2026-12-30 UTC: Shipped in [PR #623][pr-623] ([`59cb518b`][commit-59cb518b]).

[pr-623]: https://github.com/victor-software-house/verctl/pull/623
[commit-59cb518b]: https://github.com/victor-software-house/verctl/commit/59cb518b
