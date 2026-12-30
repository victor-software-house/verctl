# `npm-registry-protocol` Specification

## Purpose

Direct HTTP wire contract for npm-compatible package publishing, OIDC token exchange, trusted-publisher setup, and post-publish readiness checks in `verctl-registry`.

## Requirements

### Requirement: Direct npm write endpoints accept any `2xx` status

`PUT <registry>/<escaped-name>` SHALL treat any `2xx` HTTP status (including `200 OK`, `201 Created`, and `202 Accepted`) as `Published`.
`POST <registry>/-/package/<escaped-name>/trust` and `POST <registry>/-/npm/v1/oidc/token/exchange/package/<escaped-name>` SHALL likewise accept any `2xx` HTTP status.

#### Scenario: Live registry answers `202 Accepted` on first publish

- **WHEN** `PUT https://registry.npmjs.org/@acme%2fpkg` returns `202 Accepted` with `{"success":true}`
- **THEN** `npm_publish` returns `NpmPublishOutcome::Published`
- **AND** `verctl` proceeds to post-publish readiness polling

### Requirement: Direct npm publish treats `409` and duplicate `403` refusals as already published

When `PUT <registry>/<escaped-name>` returns `409 Conflict`, or `403 Forbidden` with an already-published refusal after checking `E_STAGE_REQUIRED`, `verctl-registry` SHALL return `AlreadyPublished`.

#### Scenario: Live registry answers `403 Forbidden` on a retried publish

- **WHEN** `PUT https://registry.npmjs.org/@acme%2fpkg` returns `403 Forbidden` with `{"error":"You cannot publish over the previously published versions: 0.0.1."}`
- **THEN** `npm_publish` returns `NpmPublishOutcome::AlreadyPublished`

#### Scenario: Staged-publish gate stays an error

- **WHEN** `PUT https://registry.npmjs.org/@acme%2fpkg` returns `403 Forbidden` containing `E_STAGE_REQUIRED`
- **THEN** `npm_publish` returns `RegistryError::StageRequired`

### Requirement: `npm-auth-type: web` is sent only for interactive web-auth flows

`POST /-/v1/login`, `GET` and `POST /-/package/<escaped-name>/trust`, and interactive `NpmWebSession::publish` calls SHALL send `npm-auth-type: web`.
Non-interactive `npm_publish` uploads using CI OIDC tokens or static tokens SHALL omit `npm-auth-type`.

#### Scenario: CI OIDC publish omits `npm-auth-type`

- **WHEN** `npm_publish` uploads a packed tarball with an OIDC-exchanged bearer token
- **THEN** the `PUT` request carries `npm-command: publish` and no `npm-auth-type` header

#### Scenario: Interactive bootstrap publish sends `npm-auth-type: web`

- **WHEN** `NpmWebSession::publish` uploads a packed tarball during `verctl release bootstrap`
- **THEN** the `PUT` request carries `npm-auth-type: web` and `npm-command: publish`

### Requirement: Post-publish readiness accepts `2xx` tarball probes and fails fast on blocked or staged versions

`npm_version_ready` SHALL accept any `2xx` status from `HEAD <dist.tarball>` or, on `405` or `501`, a `GET <dist.tarball>` with `Range: bytes=0-0`, without reading the response body.
While waiting, `wait_listed_with_token` SHALL query `GET /-/package/<escaped-name>/version/<version>/status` with a token and fail fast on `blocked`, `deleted`, or `staged`, naming the package version and lifecycle state.

#### Scenario: Registry rejects `HEAD` with `405` and serves `206` to ranged `GET`

- **WHEN** `GET <registry>/@acme%2fpkg` returns `dist.tarball` on the same origin, `HEAD <dist.tarball>` returns `405 Method Not Allowed`, and `GET <dist.tarball>` with `Range: bytes=0-0`, `Cache-Control: no-cache`, and `Authorization: Bearer tok` returns `206 Partial Content`
- **THEN** `npm_version_ready` returns `Ok(true)` without reading the response body

#### Scenario: Registry rejects `HEAD` with `501` and serves `404` or `503` on ranged `GET`

- **WHEN** `HEAD <dist.tarball>` returns `501 Not Implemented` and the fallback `GET <dist.tarball>` with `Range: bytes=0-0` returns `404 Not Found` or `503 Service Unavailable`
- **THEN** `npm_version_ready` returns `Ok(false)` for `404` and `lookup::Unavailable` for `503`

#### Scenario: Cross-origin tarball omits bearer auth on both `HEAD` and fallback `GET`

- **WHEN** `dist.tarball` has a different origin from `<registry>`, `HEAD <dist.tarball>` returns `405`, and fallback `GET <dist.tarball>` returns `200 OK`
- **THEN** neither the `HEAD` probe nor the fallback `GET` probe sends an `Authorization` header

#### Scenario: Registry blocks a version during async validation

- **WHEN** `GET <registry>/@acme%2fpkg` returns `404` and `GET <registry>/-/package/@acme%2fpkg/version/0.0.1/status` returns `200` with `{"status":"blocked"}`
- **THEN** `wait_listed_with_token` fails immediately naming `@acme/pkg@0.0.1` and `blocked` without exhausting remaining retry delays

### Requirement: Packed manifest `publishConfig.tag` acts as default dist-tag fallback

When building the publish JSON document in `inspect_packed_tarball`, `verctl-registry` SHALL honor `publishConfig.tag` when the caller passed the default `"latest"` dist-tag.
An explicit non-default dist-tag (such as `"rc"` for release candidates) SHALL take precedence over `publishConfig.tag` so candidate publishes never move `latest`.

#### Scenario: Stable package sets `publishConfig.tag`

- **WHEN** `package.json` declares `"publishConfig": {"tag": "next"}` and `inspect_packed_tarball` runs with `dist_tag = "latest"`
- **THEN** `dist-tags` in the publish document uses `"next"`

#### Scenario: Prerelease candidate overrides `publishConfig.tag`

- **WHEN** `package.json` declares `"publishConfig": {"tag": "latest"}` and `inspect_packed_tarball` runs with `dist_tag = "rc"`
- **THEN** `dist-tags` in the publish document uses `"rc"`

### Requirement: Interactive web-auth OTP tokens are single-use per HTTP operation

`InteractiveStepMachine::on_reply` SHALL evict `cached_otp` when an operation completes with `Ready`, in addition to evicting it on `401` and `429`.
Each subsequent HTTP call in `NpmWebSession` (such as `POST /-/package/<escaped-name>/trust` after `GET /-/package/<escaped-name>/trust`) SHALL start with no `npm-otp` header so npm issues fresh `authUrl` and `doneUrl` challenge URLs instead of rejecting a spent `npm-otp` with `401` without challenge URLs.

#### Scenario: Creating trust after listing trust starts without the spent list OTP

- **WHEN** `GET /-/package/@acme%2fweb/trust` consumes a browser OTP and succeeds, and `NpmWebSession::ensure_github_trust` then calls `POST /-/package/@acme%2fweb/trust`
- **THEN** the first `POST /-/package/@acme%2fweb/trust` request carries no `npm-otp` header
- **AND** resolves a fresh `401` `authUrl`/`doneUrl` challenge when npm requires 2FA

### Requirement: Interactive web-login tokens are revoked best-effort on session exit

Sessions created by `NpmWebSession::login` SHALL send `DELETE <registry>/-/user/token/<encoded-token>` with `npm-command: logout` on drop or `close()`.
Caller-supplied `with_token` sessions SHALL NOT be revoked.
`2xx`, `401`, `404`, `405`, and `501` SHALL exit silently; other failures SHALL emit at most a redacted warning and SHALL NOT fail the caller.

#### Scenario: Logged-in session revokes its token on drop

- **WHEN** `NpmWebSession::login` mints a session token and the session drops
- **THEN** `verctl-registry` sends `DELETE <registry>/-/user/token/<encoded-token>` with `npm-command: logout`

#### Scenario: Revocation failure warns without breaking the caller

- **WHEN** `DELETE <registry>/-/user/token/<encoded-token>` returns `500 Internal Server Error`
- **THEN** `NpmWebSession` emits a redacted warning through its warning sink and returns without error or panic

### Requirement: GitHub Packages registry checks authenticate only with exact-origin GitHub tokens

`is_github_packages_registry` SHALL match only `https://npm.pkg.github.com` on the default HTTPS port with no embedded credentials.
When `VERCTL_REGISTRY_TOKEN` is unset, `Check::Npm`, `pending`, `upload_action`, and `publish_checked_with_listing` SHALL fall back to the resolved GitHub token only for that exact origin.
They SHALL NOT forward a GitHub token to any other registry or child process.

#### Scenario: Private GitHub Packages check falls back to resolved GitHub token

- **WHEN** `Check::Npm` targets `https://npm.pkg.github.com`, `VERCTL_REGISTRY_TOKEN` is unset, and `GITHUB_TOKEN` is set
- **THEN** `Check::bearer_token`, `pending`, `upload_action`, and `publish_checked_with_listing` authenticate the probe with the GitHub token

#### Scenario: Explicit registry token overrides GitHub token on GitHub Packages

- **WHEN** `Check::Npm` targets `https://npm.pkg.github.com` and both `VERCTL_REGISTRY_TOKEN` and `GITHUB_TOKEN` are set
- **THEN** `Check::bearer_token` selects `VERCTL_REGISTRY_TOKEN`

#### Scenario: Non-GitHub or spoofed npm registry never receives a GitHub token

- **WHEN** `Check::Npm` targets `https://registry.npmjs.org`, `http://npm.pkg.github.com`, `https://npm.pkg.github.com:8443`, or `https://npm.pkg.github.com.evil.example` with only `GITHUB_TOKEN` set
- **THEN** `is_github_packages_registry` returns `false`, `npm_token_from_env` returns `None`, and `Check::bearer_token` returns `None`
