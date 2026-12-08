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

`npm_version_ready` SHALL accept any `2xx` HTTP status from `HEAD <dist.tarball>`.
While `wait_listed_with_token` waits for an npm package version to appear in its packument and tarball endpoint, it SHALL query `GET /-/package/<escaped-name>/version/<version>/status` when a token is available.
When that endpoint reports `blocked`, `deleted`, or `staged`, `wait_listed_with_token` SHALL exit non-zero immediately with a message naming the package version and lifecycle state.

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
