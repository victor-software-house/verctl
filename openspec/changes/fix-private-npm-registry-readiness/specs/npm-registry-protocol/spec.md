## MODIFIED Requirements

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

## ADDED Requirements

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
