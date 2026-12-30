# bok-ergonomics Specification

## Purpose

Workspace-wide `bok` derive ergonomics (compile-time TLS ledger defaults, `bok::EnumStr` codecs, builders without `too_many_arguments` suppressions) and lockstep `bok`/`ctl-core` dependency hygiene.

## Requirements

### Requirement: Workspace adopts `bok` and `ctl-core` in lockstep

The workspace manifest SHALL declare `bok` with `default-features = false` and pin `ctl-core` and `ctl-fixture` to matching versions in lockstep.
Each member crate SHALL enable only the `bok` features it uses, with zero duplicate crate versions in `cargo deny check`.

#### Scenario: Dependency audit stays clean without new skips

- **WHEN** CI runs `cargo deny check` across the workspace
- **THEN** `cargo deny check` passes with zero duplicate `bok` or `toml_edit` versions and no new `deny.toml` skips

### Requirement: TLS host ledger loads defaults at compile time via `bok::Defaults`

`PqHostLedger::embedded()` in `verctl-registry` SHALL load its default host lists from `src/http/tls/hosts.toml` at compile time via `bok::Defaults`, normalized (trimmed, lowercased, non-empty) with zero `expect_used` suppressions; `PqHostLedger::parse` and `toml_edit` remain for `probe::update_hosts_toml`.

#### Scenario: Strict post-quantum (PQ) and legacy host lists resolve without runtime parsing

- **WHEN** `PqHostLedger::embedded()` is queried for `crates.io` and a legacy host from `src/http/tls/hosts.toml`
- **THEN** both resolve from compiled static data normalized to lowercase and `crates/registry/src/http/tls.rs` contains no `expect_used` suppression

### Requirement: Unit enum string codecs derive `bok::EnumStr`

Unit enums with canonical string representations in `verctl-core`, `verctl-release`, and `verctl-cli` SHALL derive `bok::EnumStr` and delegate `as_str`, `Display`, `FromStr`, and `parse_str` to the generated implementation.

#### Scenario: Parsing environment values and paths accepts aliases and trimmed whitespace

- **WHEN** `VERCTL_PQC_REQUIRED=" strict "` is parsed via `PqPolicy::parse_env(Some(" strict "))` and `"ver.yml"` is parsed via `ConfigFormat::from_path`
- **THEN** `PqPolicy::parse_env` returns `PqPolicy::StrictAll` and `ConfigFormat::from_path` returns `Some(ConfigFormat::Yaml)`

### Requirement: Internal multi-argument functions eliminate `too_many_arguments` suppressions

Internal functions with eight or more parameters (`pending`, `run_pending`, `state_of_with`, `bootstrap_packed_npm`, and `append_npm_bootstrap`) SHALL use `#[bok::builder]` so zero `#[expect(clippy::too_many_arguments)]` suppressions remain across `verctl` crates while preserving `max-fn-params-bools = 0`.

#### Scenario: Clippy runs without argument-count suppressions

- **WHEN** `rg 'too_many_arguments' crates/` is run across the workspace
- **THEN** zero matches are returned and CI `clippy --all-targets` passes
