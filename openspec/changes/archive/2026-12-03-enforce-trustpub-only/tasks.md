# Tasks

## 1. Config schema and crates.io REST API

- [x] 1.1 Add `trusted_publishing_only` (default `true`, per-package overridable) and `trusted_publishing_only_of` to `verctl-core/src/config.rs` with unit tests.
- [x] 1.2 Add `verctl-registry/src/trustpub_only.rs` (`PublishAccess`, `TrustpubOnlyOutcome`, `crates_io_trustpub_only`, `crates_io_set_trustpub_only`) with `wiremock` tests and `GET`/`PATCH /api/v1/crates/{name}` checks in `openapi_contract.rs`.

## 2. Enforcement in `release trust`, `release bootstrap`, `check registry`, and `check trust`

- [x] 2.1 Update `first_publish.rs`, `trust.rs`, `bootstrap.rs`, and `publish.rs` to enforce `trustpub_only = true` by default after confirming the GitHub trusted publisher entry, respecting config and `--allow-token-publish` opt-outs and touching only newly created crates in `bootstrap`.
- [x] 2.2 Update `registry_check.rs`, `trust_check.rs`, `verctl/src/cli.rs`, `verctl/src/main.rs`, and `verctl/src/presentation.rs` to check `crate.trustpub_only` in both `check registry` and `check trust` and display clear statuses and fixes.

## 3. Tests, live staging proof, docs, and changeset

- [x] 3.1 Update integration tests (`registry.rs`, `first_publish.rs`, `staging_smoke.rs`) and operator surfaces (`.ctl/operator/instructions.md.jinja`, `.ctl/templates/SKILL.md.jinja`, `verctl/src/instructions.md`, `skills/verctl/SKILL.md`) plus a `patch!` `.changeset/` fragment.
- [x] 3.2 Verify `check:structure`, `lint:patterns`, `openspec validate`, `q check`, PR CI, and live `staging-smoke.yml` / `crates-io-contract.yml`, then run the one-time rollout across existing crates before bumping consumer repos.
  Evidence (2026-12-03 UTC): shipped in [default trustpub_only enforcement][pr-508] (`v0.9.3`) and [workspace bootstrap OIDC deferral][pr-510] (`v0.9.4`).
  Live [crates.io OpenAPI contract][run-contract] and [staging smoke][run-smoke] runs passed.
  All 46 OIDC-trusted owned crates now enforce `trustpub_only = true`, leaving `herdr-sdk` unchanged with no trusted publisher config.
  [Self-release][run-release] and [Consumers][run-consumers] passed for `v0.9.4`.

[pr-508]: https://github.com/victor-software-house/verctl/pull/508
[pr-510]: https://github.com/victor-software-house/verctl/pull/510
[run-contract]: https://github.com/victor-software-house/verctl/actions/runs/47066596365
[run-smoke]: https://github.com/victor-software-house/verctl/actions/runs/47066602473
[run-release]: https://github.com/victor-software-house/verctl/actions/runs/47081209932
[run-consumers]: https://github.com/victor-software-house/verctl/actions/runs/47083184608
