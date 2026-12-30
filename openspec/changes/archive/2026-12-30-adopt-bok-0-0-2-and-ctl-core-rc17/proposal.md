# Adopt `bok` 0.0.2 and `ctl-core` 0.9.0-rc.17 across `verctl`

Queue row: [VER-203][tasks].

## Motivation

`verctl` currently pins `bok` `0.0.1` and `ctl-core`/`ctl-fixture` `=0.9.0-rc.16` in [Cargo.toml][cargo-toml].
[`bok` 0.0.2][bok-pr-30] adds `#[bok(const)]`, `#[bok(start_fn)]`, `#[bok(const_fn)]` on `With`, `#[bok(trim)]` and `const fn parse_str` on `EnumStr`, and TOML-backed `bok::Defaults`.
Because `ctl-core` depends on `bok` and `verctl` enforces `multiple-versions = "deny"` in [deny.toml][deny-toml], `verctl` must bump `bok` `0.0.2` and `ctl-core`/`ctl-fixture` `=0.9.0-rc.17` in lockstep.

A workspace audit of `verctl` found substantial hand-rolled boilerplate that `bok` 0.0.2 replaces directly:

1. `crates/registry` parses the embedded `src/http/tls/hosts.toml` at runtime via `toml_edit` with `#[expect(clippy::expect_used)]` instead of compile-time `bok::Defaults`, and its `OpenApiSpec`, `SessionRetryConfig`, `PqPolicy`, and `PqWarnings` types still target `bok` `0.0.1`.
2. 20 unit enums across `verctl-core`, `verctl-release`, and `verctl-cli` hand-roll `as_str`, `FromStr`, `Display`, and variant arrays.
3. 5 internal functions carry `#[expect(clippy::too_many_arguments)]` suppressions (`pending`, `run_pending`, `state_of_with`, `bootstrap_packed_npm`, `append_npm_bootstrap`), alongside telescopic option-helper ladders in `verctl-release`, `verctl-github`, and `verctl-core`.
4. Over 15 config, request, and target structs hand-roll `with_*` setters, getters, or `let mut` initialization blocks.

## Changes

1. Bump `bok` to `0.0.2` (`default-features = false` in [Cargo.toml][cargo-toml] with per-crate feature selection) and `ctl-core`/`ctl-fixture` to `=0.9.0-rc.17` once `ctl-core` (`CTC-098`) publishes.
2. Upgrade `verctl-registry` to `bok` 0.0.2: `const` + `start_fn` on `OpenApiSpec`, `const_fn` on `SessionRetryConfig`, `trim` + `const fn parse_str` on `PqPolicy`/`PqWarnings`, and compile-time `bok::Defaults` on `PqHostLedger::embedded()` (deleting runtime parsing and `expect_used` for the embedded ledger while keeping `PqHostLedger::parse` for `probe::update_hosts_toml`).
3. Derive `bok::EnumStr` across all 20 hand-rolled unit enums in `verctl-core`, `verctl-release`, and `verctl-cli`.
4. Adopt `bok::Getters`, `bok::With`, `bok::Builder`, and `#[bok::builder]` across `verctl-core`, `verctl-git`, `verctl-github`, and `verctl-release`, removing all 5 `#[expect(clippy::too_many_arguments)]` suppressions and telescopic helper ladders while keeping `max-fn-params-bools = 0` clean.

## Capabilities

### New Capabilities

- [`bok-ergonomics`][spec-bok]: Workspace-wide `bok` 0.0.2 and `ctl-core` `0.9.0-rc.17` adoption, compile-time TLS host defaults, `EnumStr` unit-enum codecs, and zero `too_many_arguments` suppressions.

### Modified Capabilities

None.
CLI flags, config schemas, JSON output, and registry wire formats stay unchanged.

## Impact

- Workspace [Cargo.toml][cargo-toml], `Cargo.lock`, and member manifests for `verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, and `verctl-cli`.
- Source modules across `crates/registry`, `crates/core`, `crates/git`, `crates/github`, `crates/release`, and `crates/cli`.
- Ships in a single patch changeset once `ctl-core` `0.9.0-rc.17` is live on crates.io.

[tasks]: ../../../../tasks.yaml
[cargo-toml]: ../../../../Cargo.toml
[deny-toml]: ../../../../deny.toml
[spec-bok]: specs/bok-ergonomics/spec.md
[bok-pr-30]: https://github.com/victor-software-house/bok/pull/30
