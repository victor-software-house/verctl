# Tasks: Fix private GitHub Packages npm readiness probes and token routing

Tracked as [VER-204][tasks].

## 1. Exact-origin helper and ranged `GET` tarball fallback

- [x] 1.1 Add `GITHUB_PACKAGES_REGISTRY` and [`is_github_packages_registry`][npm-mod] using `Url::parse` exact-origin matching and reuse it in [`crates/registry/src/lib.rs`][registry-lib], [`npm_auth.rs`][npm-auth], [`setup/npm.rs`][setup-npm], and [`setup/init/inspect.rs`][init-inspect].
  Verify: `rg 'npm\.pkg\.github\.com' crates/` finds no ad-hoc origin string comparisons in production modules, and `rstest` origin edge-case tests pass on the build box.
  Note (2026-12-29 UTC): verified with `rg -n 'npm\.pkg\.github\.com' crates/` and 15 `rstest` origin cases in [`readiness.rs`][npm-readiness-tests] (all passed).
- [x] 1.2 Update [`npm_version_ready`][npm-client] to fall back from `HEAD` `405` or `501` to `GET` with `Range: bytes=0-0`, `Cache-Control: no-cache`, and same-origin `Authorization`, dropping responses without reading bodies.
  Verify: `wiremock` tests in [`readiness.rs`][npm-readiness-tests] pass for `HEAD 405`/`501` fallback (`206`, `200`, `404`, `503`) and same-origin vs cross-origin auth stripping.
  Note (2026-12-29 UTC): verified in [`readiness.rs`][npm-readiness-tests] across `405`/`501` -> `206`/`200`/`404`/`503`/`403` and cross-origin auth stripping (all passed).

## 2. Origin-scoped GitHub token routing for `Check::Npm`

- [x] 2.1 Restrict [`npm_token_from_env`][registry-lib] to read `GITHUB_TOKEN` only when `is_github_packages_registry(registry)` is true, and add additive [`Check::bearer_token`][registry-lib].
  Verify: `rstest` and `wiremock` tests in [`readiness.rs`][npm-readiness-tests] prove `GITHUB_TOKEN` is used only for exact-origin `https://npm.pkg.github.com` and never sent to other hosts.
  Note (2026-12-29 UTC): verified via 15 `rstest` cases and a `wiremock` non-GitHub registry isolation test in [`readiness.rs`][npm-readiness-tests] (all passed).
- [x] 2.2 Thread the resolved GitHub token through `QueryContext` in [`pending`][pending-rs], `UploadPolicy` in [`upload_action`][bootstrap-defer], and `UploadEnv` in [`run_uploads`][upload-rs] and [`publish_checked_with_listing`][upload-rs].
  Verify: unit and `wiremock` tests in [`pending/tests.rs`][pending-tests] and [`publish/tests/npm_readiness.rs`][publish-npm-tests] pass on the build box.
  Note (2026-12-29 UTC): verified all 443 `verctl-release` tests passing, including token routing, non-leakage, and ranged-`GET` fallback tests.

## 3. Release hygiene and verification

- [x] 3.1 Add a patch changeset under `.changeset/` and verify [`openspec validate --all --strict`][spec-npm] and `mise run specs:budget` pass.
  Verify: `mise run specs && mise run specs:budget` exits 0 locally.
  Note (2026-12-29 UTC): `openspec validate --all --strict --no-interactive` passed (79/79), `specs:budget` passed, and `ver check` validated 1 fragment.
- [x] 3.2 Run `mise run verify` inside an ephemeral build box and confirm all offline checks, tests, lints, docs, and feature checks pass.
  Verify: `mise run verify` exits 0 on the ephemeral build box with zero leftover boxes.
  Note (2026-12-29 UTC): full `MISE_ENV=ci,checks mise run -c verify` exited 0 on an ephemeral 8x16 build box (2,025 tests passed, 0 failed; zero leftover boxes).

[tasks]: ../../../../tasks.yaml
[npm-mod]: ../../../../crates/registry/src/npm.rs
[npm-client]: ../../../../crates/registry/src/npm/client.rs
[npm-readiness-tests]: ../../../../crates/registry/src/npm/tests/readiness.rs
[registry-lib]: ../../../../crates/registry/src/lib.rs
[pending-rs]: ../../../../crates/release/src/pending.rs
[pending-tests]: ../../../../crates/release/src/pending/tests.rs
[bootstrap-defer]: ../../../../crates/release/src/publish/bootstrap_defer.rs
[upload-rs]: ../../../../crates/release/src/publish/upload.rs
[npm-auth]: ../../../../crates/release/src/publish/npm_auth.rs
[publish-npm-tests]: ../../../../crates/release/src/publish/tests/npm_readiness.rs
[setup-npm]: ../../../../crates/release/src/setup/npm.rs
[init-inspect]: ../../../../crates/release/src/setup/init/inspect.rs
[spec-npm]: specs/npm-registry-protocol/spec.md
