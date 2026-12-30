# Design: Private GitHub Packages npm readiness probes and token routing

## Context

`verctl` publishes npm-compatible packages directly over HTTP through [`verctl-registry`][registry-lib] and verifies package readiness before and after upload via [`Check::Npm`][registry-lib].
Two protocol mismatches broke private GitHub Packages (`https://npm.pkg.github.com`) releases:

1. [`npm_version_ready`][npm-client] only sent `HEAD <dist.tarball>`, which GitHub Packages rejects with `405 Method Not Allowed`.
2. Readiness checks in [`pending`][pending-rs], [`upload_action`][bootstrap-defer], and [`publish_checked_with_listing`][upload-rs] omitted the resolved GitHub token when `VERCTL_REGISTRY_TOKEN` was unset, producing `401 Unauthorized` on private packuments, while [`npm_token_from_env`][registry-lib] accepted `GITHUB_TOKEN` for arbitrary registries.

This design belongs to [VER-204][tasks].

## Decisions

### 1. Exact-origin GitHub Packages predicate in `verctl-registry`

Add `GITHUB_PACKAGES_REGISTRY` and [`is_github_packages_registry`][npm-mod] using `Url::parse`:

1. `scheme() == "https"` (never send credentials over plaintext `http`).
2. `host_str() == Some("npm.pkg.github.com")` (rejects prefix or suffix spoof hosts and path substrings).
3. `port().is_none()` (default HTTPS port `443` normalizes to `None`; non-default ports are rejected).
4. `username().is_empty() && password().is_none()` (rejects embedded credentials).

Reuse this single predicate in [`crates/registry/src/lib.rs`][registry-lib], [`npm_auth.rs`][npm-auth], [`setup/npm.rs`][setup-npm], and [`setup/init/inspect.rs`][init-inspect].

- **Alternative considered: string suffix or prefix equality (`trim_end_matches('/') == "https://npm.pkg.github.com"`).**
  Rejected because duplicated string comparisons miss uppercase hosts, org-scoped paths (`https://npm.pkg.github.com/<org>`), and explicit `:443`, while `.contains(...)` matches spoofed hosts.
- **Override and disable path:** configuring any other registry URL in `.config/ver.toml` or `package.json` disables GitHub Packages matching automatically.

### 2. Tarball probe `HEAD` with `GET Range: bytes=0-0` fallback

Update [`npm_version_ready`][npm-client] with two small private helpers (`build_tarball_probe` and `classify_tarball_probe`):

1. Send `HEAD <dist.tarball>` with `Cache-Control: no-cache` and same-origin `Authorization: Bearer <token>`.
2. If the status is `405 Method Not Allowed` or `501 Not Implemented`, drop the `HEAD` response and send `GET <dist.tarball>` with `Range: bytes=0-0`, `Cache-Control: no-cache`, and the same origin-gated `Authorization` header.
3. Classify the response without reading its body: `is_success()` (`200`, `206`, and any other `2xx`) returns `Ok(true)`; `404` returns `Ok(false)`; transient statuses (`lookup::no_answer`) return `Err(lookup::unavailable(...))`; any other status fails with the method and URL.

- **Alternative considered: always send `GET` with `Range: bytes=0-0`, or skip tarball probing for GitHub Packages.**
  Rejected because `HEAD` avoids unnecessary range-GET semantics on registries that support it (such as `registry.npmjs.org`), and skipping the tarball probe weakens readiness guarantees when CDN artifacts lag packument updates.
- **Override and disable path:** a package can replace or disable the built-in probe by setting `query` (or `query = []`) in `.config/ver.toml`.

### 3. Origin-scoped GitHub token routing on `Check::Npm`

1. Update [`npm_token_from_env`][registry-lib] to take `(registry, env)` and inspect `GITHUB_TOKEN` only when `is_github_packages_registry(registry)` is true, after `BUN_CONFIG_TOKEN`, `NPM_TOKEN`, and `NODE_AUTH_TOKEN`.
2. Add additive [`Check::bearer_token`][registry-lib]: returns a non-empty explicit `registry_token` first, else returns `github_token` only for `Check::Npm { registry, .. }` where `is_github_packages_registry(registry)` holds, and returns `None` for all other checks and registries.
3. Thread the resolved GitHub token through `QueryContext` in [`pending`][pending-rs], `UploadPolicy` in [`upload_action`][bootstrap-defer], and `UploadEnv` in [`run_uploads`][upload-rs] and [`publish_checked_with_listing`][upload-rs] (and as `GITHUB_TOKEN` fallback in [`resolve_npm_token`][npm-auth] when `GITHUB_TOKEN` is unset in env).
4. Keep child process environments unchanged: `github_token` is never added to subprocess `env` vectors.

- **Alternative considered: inject `("GITHUB_TOKEN", token)` into `QueryContext.env` and `query_env`.**
  Rejected because `query_env` feeds subprocess `Check::Query` and publisher child processes, which must never receive `GITHUB_TOKEN` or `GH_TOKEN`.
- **Override and disable path:** setting `VERCTL_REGISTRY_TOKEN` (or `--registry-token-env`) always overrides the GitHub token fallback; targeting any registry other than `https://npm.pkg.github.com` disables the fallback completely.

## Risks and Compatibility

1. Public signatures on [`verctl-registry`][registry-lib] and [`verctl-release`][pending-rs] remain unchanged; `GITHUB_PACKAGES_REGISTRY`, `is_github_packages_registry`, and `Check::bearer_token` are strictly additive.
2. Dropping the fallback `GET` response immediately after inspecting status and headers prevents buffering full tarballs even if a registry ignores `Range: bytes=0-0` and responds with `200 OK`.
3. `reqwest` strips sensitive `Authorization` headers across cross-origin redirects, and `same_origin` prevents sending `Authorization` when `dist.tarball` points directly to a different origin.

[npm-mod]: ../../../../crates/registry/src/npm.rs
[npm-client]: ../../../../crates/registry/src/npm/client.rs
[registry-lib]: ../../../../crates/registry/src/lib.rs
[pending-rs]: ../../../../crates/release/src/pending.rs
[bootstrap-defer]: ../../../../crates/release/src/publish/bootstrap_defer.rs
[upload-rs]: ../../../../crates/release/src/publish/upload.rs
[npm-auth]: ../../../../crates/release/src/publish/npm_auth.rs
[setup-npm]: ../../../../crates/release/src/setup/npm.rs
[init-inspect]: ../../../../crates/release/src/setup/init/inspect.rs
[tasks]: ../../../../tasks.yaml
