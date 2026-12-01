# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Gate, registry origin, and naming overhaul

- [ ] 1.1 Replace `freeze` with `gate` (`Gate::{Open, Blocked, Advisory, Bypassed, Unavailable}`, `Enforcement`, `BYPASS_LABEL = "verctl: bypass-gate"`), rename JSON keys (`"gate"`, `"enforcement"`), and update tests.
  Verify: PR CI `verify` passes including `freeze`/`gate`, `registry`, and `status` tests.
- [ ] 1.2 Split `registry_check` into `registry` and `trust` check modules, fold `first_publish` into `trust`, and replace `held: bool` with typed `Origin::{DefaultBranch, PostTagMember, PullRequest}` on structs and JSON.
  Verify: PR CI `verify` passes with JSON snapshots asserting `"origin"` and absence of `"held"`.
- [ ] 1.3 Rename all 17 participle/invented-noun types and strip redundant module prefixes across the codebase; eliminate every `hold`/`held`/`holds` identifier, string, comment, and doc line.
  Verify: `rg -i '\b(hold|holds|held)\b' src tests .ctl/templates .ctl/operator AGENTS.md README.md docs/served-files.md .github/workflows/release.yml` returns zero matches, and PR CI `verify` passes.

## 2. Six-crate virtual Cargo workspace

- [ ] 2.1 Switch Copier answers to `layout: workspace`, add `wrappers` rules to `deny.toml` (`gix` -> `verctl-git`, `octocrab`/`tokio` -> `verctl-github`, `clap` -> `verctl`), and create the six workspace crates (`verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, `verctl`) with shared `[workspace.package]` and `[workspace.lints]`.
  Verify: PR CI `verify`, `deny:advisories`, and `cargo package` pass across all six crates.
- [ ] 2.2 Consolidate the 21 separate integration tests into `verctl/tests/it/main.rs` and narrow internal crate APIs to `pub(crate)`.
  Verify: PR CI `verify` runs all integration test suites through the single `it` binary.
- [ ] 2.3 Update `.ctl/ver.yaml` with workspace internal-dependency `pins` and `prepare.after: [cargo, update, --workspace]`, and verify `.github/workflows/self-release.yml` builds `verctl` from the workspace cleanly.
  Verify: PR CI `verify` and `check:repo` pass.

## 3. Operator surfaces and changeset

- [ ] 3.1 Update `.ctl/operator/instructions.md.jinja`, `.ctl/templates/SKILL.md.jinja`, regenerated `src/instructions.md` and `skills/verctl/SKILL.md`, `AGENTS.md`, `README.md`, and `docs/served-files.md`.
  Verify: `operator_docs`, `lint:md`, `lint:typos`, and `lint:prose` pass in PR CI.
- [ ] 3.2 Write a `patch!` changeset listing all breaking library, JSON (`gate`, `enforcement`, `origin`), and label (`verctl: bypass-gate`) changes.
  Verify: PR CI `semver` passes with the `patch!` Breaking section.
