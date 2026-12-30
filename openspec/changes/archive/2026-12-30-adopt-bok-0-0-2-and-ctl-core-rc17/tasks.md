# Tasks: Adopt `bok` 0.0.2 and `ctl-core` 0.9.0-rc.17 across `verctl`

Queue row: [VER-203][tasks].
Design: [design.md][design].

## 1. Wave 1: Lockstep dependency bump, `verctl-registry` 0.0.2 upgrades, and `EnumStr`

- [x] 1.1 After `ctl-core` `0.9.0-rc.17` publishes to crates.io, bump `bok` to `0.0.2` (`default-features = false`) and `ctl-core`/`ctl-fixture` to `=0.9.0-rc.17` in [Cargo.toml][cargo-toml], update `Cargo.lock`, and enable scoped `bok` features per member crate.
  Verify: `mise run deps` locally and CI `cargo deny check` pass with zero duplicate versions.
  2026-12-30 UTC: Shipped in [PR #675][pr-675] ([`539a5c6a`][commit-539a5c6a]); later upgraded through `bok` `0.0.5` in [PR #686][pr-686].
- [x] 1.2 Upgrade `verctl-registry` to `bok` 0.0.2: `const` + `start_fn` on `OpenApiSpec`, `const_fn` on `SessionRetryConfig`, `trim` + `const fn parse_str` on `PqPolicy`/`PqWarnings`, and compile-time `bok::Defaults` on `PqHostLedger::embedded()` (removing embedded runtime parsing and `expect_used` while keeping `PqHostLedger::parse` for `probe::update_hosts_toml`).
  Verify: CI `Verify` passes all `verctl-registry` unit, TLS, and OpenAPI contract tests.
  2026-12-30 UTC: Shipped in [PR #675][pr-675] ([`539a5c6a`][commit-539a5c6a]).
- [x] 1.3 Derive `bok::EnumStr` across all 20 hand-rolled unit enums in `verctl-core`, `verctl-release`, and `verctl-cli`, preserving all canonical names, aliases, and error messages.
  Verify: CI `Verify` passes all unit, snapshot, and CLI parsing tests.
  2026-12-30 UTC: Shipped in [PR #675][pr-675] ([`539a5c6a`][commit-539a5c6a]).

## 2. Wave 2: `Getters`, `With`, `Builder`, and zero `too_many_arguments`

- [x] 2.1 Derive `bok::Getters` on `lockfile::Member`, `verctl_git::MergeBase`, `rate_limit::Bucket`, and `ReleaseRecord`, and derive `bok::With` / `bok::Builder` on option, target, and request structs across `verctl-core`, `verctl-github`, and `verctl-release`.
  Verify: CI `Verify` passes with zero Clippy warnings and `max-fn-params-bools = 0`.
  2026-12-30 UTC: Shipped in [PR #676][pr-676] ([`d881d5c6`][commit-d881d5c6]).
- [x] 2.2 Replace all 5 `#[expect(clippy::too_many_arguments)]` functions (`pending`, `run_pending`, `state_of_with`, `bootstrap_packed_npm`, `append_npm_bootstrap`) and telescopic helper ladders (`plan_trust_step`, `pack_publish_document_with`, `ensure_release`, `create_pr`, `commit_branch_and_push`, `runtime/process.rs`, `asset_rules.rs`, `write_changelogs*`) with `#[bok::builder]`.
  Verify: `rg 'too_many_arguments' crates/` returns zero matches and CI `Verify` passes.
  2026-12-30 UTC: Shipped in [PR #676][pr-676] ([`d881d5c6`][commit-d881d5c6]).
- [x] 2.3 Add a `.changeset/` patch fragment, confirm all CI checks and Kody threads are green, and merge the stack into `main`.
  Verify: PR checks pass and merge queue merges the stack cleanly.
  2026-12-30 UTC: Shipped in [PR #675][pr-675] and [PR #676][pr-676] and released in `v0.10.0-rc.22`.

[tasks]: ../../../../tasks.yaml
[design]: design.md
[cargo-toml]: ../../../../Cargo.toml
[pr-675]: https://github.com/victor-software-house/verctl/pull/675
[commit-539a5c6a]: https://github.com/victor-software-house/verctl/commit/539a5c6a
[pr-676]: https://github.com/victor-software-house/verctl/pull/676
[commit-d881d5c6]: https://github.com/victor-software-house/verctl/commit/d881d5c6
[pr-686]: https://github.com/victor-software-house/verctl/pull/686
