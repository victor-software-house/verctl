# Fix private GitHub Packages npm readiness probes and token routing

## Motivation

Publishing private scoped packages to GitHub Packages (`https://npm.pkg.github.com`) fails in two readiness paths:

1. After `PUT https://npm.pkg.github.com/@scope%2fpkg` succeeds, [`npm_version_ready`][npm-client] probes `HEAD <dist.tarball>`.
   GitHub Packages rejects `HEAD` on `/download/...` tarball URLs with HTTP `405 Method Not Allowed`, failing post-publish readiness even though the upload succeeded.
   A `GET` request with `Range: bytes=0-0` and same-origin `Authorization: Bearer <token>` returns HTTP `206 Partial Content` (1 byte).
2. On a rerun where `GITHUB_TOKEN` is set and `VERCTL_REGISTRY_TOKEN` is unset, [`pending`][pending-rs], [`upload_action`][bootstrap-defer], and [`publish_checked_with_listing`][upload-rs] query `Check::Npm` with `token = None`.
   GitHub Packages rejects unauthenticated packument reads with HTTP `401 Unauthorized`.
   Meanwhile [`npm_token_from_env`][registry-lib] currently reads `GITHUB_TOKEN` from `env` for any npm registry URL instead of restricting it to `https://npm.pkg.github.com`, risking token leakage to third-party registries.

This change belongs to [VER-204][tasks].

## Changes

1. Add `GITHUB_PACKAGES_REGISTRY` and [`is_github_packages_registry`][npm-mod] using `Url::parse` exact-origin matching (`https`, host `npm.pkg.github.com`, default port, no embedded credentials) and reuse it across [`verctl-registry`][registry-lib] and [`verctl-release`][npm-auth].
2. Update [`npm_version_ready`][npm-client] to probe `HEAD <dist.tarball>` with `Cache-Control: no-cache` and same-origin bearer auth, falling back on `405` or `501` to `GET <dist.tarball>` with `Range: bytes=0-0` without buffering response bodies.
3. Restrict [`npm_token_from_env`][registry-lib] to read `GITHUB_TOKEN` only when `is_github_packages_registry(registry)` is true, and add [`Check::bearer_token`][registry-lib] to resolve explicit registry tokens before falling back to a GitHub token strictly on `https://npm.pkg.github.com`.
4. Thread the resolved GitHub token through [`pending`][pending-rs], [`upload_action`][bootstrap-defer], [`run_uploads`][upload-rs], and [`publish_checked_with_listing`][upload-rs] for exact-origin GitHub Packages checks without passing it to non-GitHub registries or child processes.
5. Add `wiremock` and `rstest` unit tests in [`readiness.rs`][npm-readiness-tests], [`pending/tests.rs`][pending-tests], and [`publish/tests/npm_readiness.rs`][publish-npm-tests], plus a patch changeset.

## Capabilities

### Modified Capabilities

- [`npm-registry-protocol`][spec-npm]: fall back from `HEAD` `405` or `501` to `GET` `Range: bytes=0-0` tarball probes, and restrict GitHub token fallback on `Check::Npm` strictly to exact-origin `https://npm.pkg.github.com`.

## Impact

1. [`crates/registry/src/npm.rs`][npm-mod], [`crates/registry/src/npm/client.rs`][npm-client], and [`crates/registry/src/lib.rs`][registry-lib].
2. [`crates/release/src/pending.rs`][pending-rs], [`crates/release/src/publish.rs`][publish-rs], [`crates/release/src/publish/bootstrap_defer.rs`][bootstrap-defer], [`crates/release/src/publish/upload.rs`][upload-rs], [`crates/release/src/publish/npm_auth.rs`][npm-auth], [`crates/release/src/setup/npm.rs`][setup-npm], and [`crates/release/src/setup/init/inspect.rs`][init-inspect].
3. [`crates/registry/src/npm/tests/readiness.rs`][npm-readiness-tests], [`crates/release/src/pending/tests.rs`][pending-tests], and [`crates/release/src/publish/tests/npm_readiness.rs`][publish-npm-tests].
4. Linked queue row: [VER-204][tasks].

[npm-mod]: ../../../../crates/registry/src/npm.rs
[npm-client]: ../../../../crates/registry/src/npm/client.rs
[npm-readiness-tests]: ../../../../crates/registry/src/npm/tests/readiness.rs
[registry-lib]: ../../../../crates/registry/src/lib.rs
[pending-rs]: ../../../../crates/release/src/pending.rs
[pending-tests]: ../../../../crates/release/src/pending/tests.rs
[publish-rs]: ../../../../crates/release/src/publish.rs
[bootstrap-defer]: ../../../../crates/release/src/publish/bootstrap_defer.rs
[upload-rs]: ../../../../crates/release/src/publish/upload.rs
[npm-auth]: ../../../../crates/release/src/publish/npm_auth.rs
[publish-npm-tests]: ../../../../crates/release/src/publish/tests/npm_readiness.rs
[setup-npm]: ../../../../crates/release/src/setup/npm.rs
[init-inspect]: ../../../../crates/release/src/setup/init/inspect.rs
[spec-npm]: specs/npm-registry-protocol/spec.md
[tasks]: ../../../../tasks.yaml
