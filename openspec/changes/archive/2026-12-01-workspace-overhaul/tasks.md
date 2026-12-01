# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Gate, registry origin, and naming overhaul

- [x] 1.1 Replace `freeze` with `gate` (`Gate::{Open, Blocked, Advisory, Bypassed, Unavailable}`, `Enforcement`, `BYPASS_LABEL = "verctl: bypass-gate"`), rename JSON keys (`"gate"`, `"enforcement"`), and update tests.
  Done in [PR #467][pr-467] and [PR #468][pr-468].
- [x] 1.2 Split `registry_check` into `registry` and `trust` check modules, fold `first_publish` into `trust`, and replace `held: bool` with typed `Origin::{DefaultBranch, PostTagMember, PullRequest}` on structs and JSON.
  Done in [PR #467][pr-467] and [PR #468][pr-468].
- [x] 1.3 Rename all 17 participle/invented-noun types and strip redundant module prefixes across the codebase; eliminate every `hold`/`held`/`holds` identifier, string, comment, and doc line.
  Done in [PR #468][pr-468]; `rg -i '\b(hold|holds|held)\b'` returned zero matches across all six crates and docs.

## 2. Six-crate virtual Cargo workspace

- [x] 2.1 Switch Copier answers to `layout: workspace`, add `wrappers` rules to `deny.toml` (`gix` -> `verctl-git`, `octocrab`/`tokio` -> `verctl-github`, `clap` -> `verctl`), and create the six workspace crates (`verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, `verctl`) with shared `[workspace.package]` and `[workspace.lints]`.
  Done in [PR #469][pr-469]; PR CI `verify`, `Advisories`, `Semver`, and `cargo package --workspace` passed.
- [x] 2.2 Consolidate the 21 separate integration tests into `verctl/tests/it/main.rs` and narrow internal crate APIs to `pub(crate)`.
  Done in [PR #469][pr-469]; all 400 integration tests passed through `it`.
- [x] 2.3 Update `.ctl/ver.yaml` with workspace internal-dependency `pins` and `prepare.after: [cargo, update, --workspace]`, and verify `.github/workflows/self-release.yml` builds `verctl` from the workspace cleanly.
  Done in [PR #469][pr-469] and verified in `Self-release` run [`46722134891`][self-release].

## 3. Operator surfaces and changeset

- [x] 3.1 Update `.ctl/operator/instructions.md.jinja`, `.ctl/templates/SKILL.md.jinja`, regenerated `verctl/src/instructions.md` and `skills/verctl/SKILL.md`, `AGENTS.md`, `README.md`, and `docs/served-files.md`.
  Done in [PR #467][pr-467], [PR #468][pr-468], and [PR #469][pr-469]; `operator_docs`, `lint:md`, `lint:typos`, and `lint:prose` passed.
- [x] 3.2 Write a `patch!` changeset listing all breaking library, JSON (`gate`, `enforcement`, `origin`), and label (`verctl: bypass-gate`) changes.
  Done in [PR #467][pr-467]; PR CI `Semver` passed on [PR #469][pr-469].

[pr-467]: https://github.com/victor-software-house/verctl/pull/467
[pr-468]: https://github.com/victor-software-house/verctl/pull/468
[pr-469]: https://github.com/victor-software-house/verctl/pull/469
[self-release]: https://github.com/victor-software-house/verctl/actions/runs/46722134891
