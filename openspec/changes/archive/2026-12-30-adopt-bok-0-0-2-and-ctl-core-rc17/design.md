# Design: Adopt `bok` 0.0.2 and `ctl-core` 0.9.0-rc.17 across `verctl`

Queue row: [VER-203][tasks].
Proposal: [proposal.md][proposal].

## Context

`verctl` enforces `multiple-versions = "deny"` in [deny.toml][deny-toml] and `max-fn-params-bools = 0` in Clippy.
`bok` `0.0.1` is currently used only in `verctl-registry`.
Because `ctl-core` `0.9.0-rc.16` pins `bok` `0.0.1`, bumping `bok` to `0.0.2` in `verctl` without bumping `ctl-core` would introduce duplicate `bok` `0.0.x` crates.
`verctl` therefore adopts `bok` `0.0.2` and `ctl-core`/`ctl-fixture` `=0.9.0-rc.17` together after `ctl-core` (`CTC-098`) publishes.

## Decisions

### 1. Lockstep bump of `bok` 0.0.2 and `ctl-core` 0.9.0-rc.17

Declare `bok = { version = "0.0.2", default-features = false }` in workspace [Cargo.toml][cargo-toml], opt each member crate into only the derives it needs (`builder`, `with`, `getters`, `enum-str`, `defaults-toml`), and bump `ctl-core` and `ctl-fixture` to `=0.9.0-rc.17` in the same commit.

- **Alternative considered:** Bump `bok` to `0.0.2` immediately and add a temporary `deny.toml` skip for `bok 0.0.1`.
- **Why it lost:** Adding a `deny.toml` skip compiles two proc-macro versions and creates follow-up cleanup.
  Waiting for `ctl-core` `0.9.0-rc.17` keeps [deny.toml][deny-toml] unchanged with zero skips.

### 2. Wave 1: `verctl-registry` upgrades and all 20 `EnumStr` codecs

1. **`verctl-registry`:**
   - `OpenApiSpec<'a>`: `#[bok(const, no_to_builder, vis = pub(crate))]` with `#[bok(start_fn)]` on `root`.
   - `SessionRetryConfig`: `#[bok(const_fn)]` on `With`.
   - `PqPolicy` and `PqWarnings`: `#[bok(rename_all = "kebab-case", case_insensitive, trim, copy)]` with `pub const fn parse_env` delegating to `Self::parse_str`.
   - `PqHostLedger`: derive `bok::Defaults` from `src/http/tls/hosts.toml` (`#[bok(key = "strict_pq.hosts")]` and `#[bok(key = "legacy_fallback.hosts")]`) for `PqHostLedger::embedded()` (normalized via trim, lowercase, and empty filtering), removing runtime `toml_edit` parsing and `#[expect(clippy::expect_used)]` on the embedded path while keeping `PqHostLedger::parse` and `toml_edit` for `probe::update_hosts_toml`.
2. **All 20 hand-rolled unit enums via `bok::EnumStr`:**
   - `verctl-core`: `Attest`, `IcloudEnvironment`, `AssetFormat`, `MacosSigning`, `NpmPacker`, `NpmAccess`, `NpmAuth`, `NpmProvenance`, `Bump`, `Group` (with aliases), `ReleaseCheck`.
   - `verctl-release`: `ConfigFormat` (with `yml` and `json` aliases and `from_path` via `parse_str`), `PackageEcosystem`, `BuiltinTarget`, `FileAction`, `publish::Check`, `packslip::Source`, `steps::StepOutcome`, `publish::hooks::HookPhase`.
   - `verctl-cli`: `DefaultedOption` (`snake_case`, `VARIANTS`).

- **Alternative considered:** Convert `DeclaredTargets` in `verctl-core` `asset_rules::KNOWN` to `#[bok(inline, const_defaults)]`.
- **Why it lost:** `bok` `0.0.2` `const_defaults` emits fixed-length arrays rather than `&'static [&'static str]` slices, so `DeclaredTargets` stays static Rust unless its schema changes.

### 3. Wave 2: `Getters`, `With`, `Builder`, and zero `too_many_arguments`

1. **`Getters`:** `verctl_core::lockfile::Member`, `verctl_git::MergeBase`, `verctl_release::rate_limit::Bucket`, and `verctl_github::ReleaseRecord`.
2. **`With` and `Builder`:**
   - Pure non-heap structs use `#[bok(const_fn)]` or `#[bok(const)]`: `CratesIo<'a>`, `StepTarget<'a>`, `SectionOptions<'a>`, `trust::Request<'a>`, `publish::Allow`, `packslip::Request<'a>`, `gate::Settings<'a>`, `NewRelease<'a>`.
   - Heap-owning structs use non-`const` `With` or `Builder`: `StepPlanPackage`, `publish::Scope`, `InitOptions`, `bootstrap::Request<'a>`, `BranchCommitRequest`, `verctl_core::Config`, `NpmPublish`, `ReleaseInput`, `ReleaseEntryInput`.
3. **Eliminate all 5 `#[expect(clippy::too_many_arguments)]` suppressions via `#[bok::builder]`:**
   - `pending::pending` (10 params), `publish::run_pending` (8 params), `pending::state::state_of_with` (8 params), `setup::npm::bootstrap_packed_npm` (8 params), and `setup::bootstrap::append_npm_bootstrap` (8 params).
4. **Collapse telescopic helper ladders via `#[bok::builder]`:** `plan_trust_step` (`const`), `pack_publish_document_with`, `ensure_release`/`create_pr`, `commit_branch_and_push`, `runtime/process.rs` runners, `asset_rules.rs` helpers, and `versioning/release.rs` `write_changelogs*`.
   Keep zero `bool` parameters everywhere (`max-fn-params-bools = 0`).

- **Alternative considered:** Keep telescopic `_with` / `_in` wrappers beside the new builders.
- **Why it lost:** Duplicate wrappers split call sites and defeat the purpose of single-entry named builders.
  Migrate internal callers directly and keep only public entry points stable.

### 4. Automatic behaviours and override paths

- `PqHostLedger` embeds `src/http/tls/hosts.toml` at compile time via `bok::Defaults`.
  Operators override TLS post-quantum (PQ) enforcement at runtime through `VERCTL_PQC_REQUIRED` (`allow-legacy`/`no`/`false`/`0` permits classical fallback on every host) and `VERCTL_PQC_WARNINGS` (`silence`/`off`/`0` suppresses fallback warnings).
- `EnumStr` `#[bok(trim)]` trims surrounding ASCII whitespace on environment and config values (`PqPolicy`, `PqWarnings`, `ConfigFormat`); exact untrimmed checks remain available via `T::NAMES`.

## Verification

All compile, clippy, unit/integration tests, `cargo-deny`, and live staging smoke tests run in GitHub Actions CI.
Local verification runs zero-compile tasks only (`mise run format`, `mise run lint:patterns`, `mise run deps`, `mise run specs`, `mise run lint:md`, `mise run lint:prose`).

[tasks]: ../../../../tasks.yaml
[proposal]: proposal.md
[cargo-toml]: ../../../../Cargo.toml
[deny-toml]: ../../../../deny.toml
