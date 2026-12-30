# Design: crates.io 2027-02-01 API compliance and OpenAPI contract expansion

## Context

The [2026-12-18 crates.io announcement][crates-io-blog] removes `versions`, `keywords`, and `categories` from the default `GET /api/v1/crates/{name}` response and enforces pagination on `GET /api/v1/crates/{name}/versions` starting 2027-02-01.

An audit of [`verctl-registry`][registry-lib] against the live [crates.io OpenAPI 3.1 schema][crates-io-openapi] shows:

1. Version existence ([`crates_io_listing`][index-rs]) and semver baseline ([`crates_io_baseline`][index-rs]) already read the sparse index and never touch the REST `/versions` endpoint.
2. [`crates_io_newest_trust`][index-rs] already sends `GET /api/v1/crates/{name}/versions?per_page=1&sort=date`.
3. [`crates_io_trustpub_only`][trustpub-only] sends bare `GET /api/v1/crates/{name}` (190,076 bytes for `verctl` before 2027-02-01) and reads only `crate.trustpub_only`.
4. [`openapi_contract`][openapi-contract] omits query-parameter checks on `/crates/{name}` and `/crates/{name}/versions`, pagination `meta` checks on `/versions` and `/trusted_publishing/github_configs`, and the `PUT /api/v1/crates/new` publish response schema.

## Decisions

### 1. Pass `?include=` on `GET /api/v1/crates/{name}` in `crates_io_trustpub_only`

[`crates_io_trustpub_only`][trustpub-only] requests `GET <base>/crates/{name}?include=` instead of bare `GET <base>/crates/{name}`.

- **Why:** crates.io's `include` query parameter takes a comma-separated list of optional sections.
  Passing an empty list (`?include=`) returns HTTP `200` with `versions: null`, `keywords: null`, `categories: null`, and `recent_downloads: null` today (961 bytes vs 190,076 bytes for `verctl`), skipping both version serialization and download-count aggregation.
- **Alternative 1 considered: keep bare `GET /api/v1/crates/{name}`.**
  Rejected because `ver check registry`, `ver check trust`, `ver release trust`, and `ver release bootstrap` would keep fetching full version lists until 2027-02-01 to read one flag.
- **Alternative 2 considered: pass `?include=downloads`.**
  Rejected because `verctl` never reads `recent_downloads`; requesting empty `?include=` avoids unnecessary server work while returning the exact same 961-byte core `crate` payload.
- **Override/disable path:** callers can override the API root with `--crates-io-api` (`VERCTL_CRATES_IO_API`).
  There is no user flag to re-enable unused `versions`/`keywords`/`categories` sections because `crates_io_trustpub_only` never consumes them.

### 2. Keep `GET /api/v1/crates/{name}/versions?per_page=1&sort=date` for `crates_io_newest_trust`

[`crates_io_newest_trust`][index-rs] keeps querying `GET /api/v1/crates/{name}/versions?per_page=1&sort=date` rather than switching to `GET /api/v1/crates/{name}?include=default_version`.

- **Why:** crates.io's `default_version` picks the highest non-yanked stable release.
  Prerelease crates (such as `0.10.0-rc.20`) would report the prior stable release instead of the latest release candidate upload.
  `per_page=1&sort=date` returns the single most recent upload regardless of prerelease status and ignores the default page-size change to 10.
- **Alternative considered: read `default_version` from `GET /api/v1/crates/{name}?include=default_version`.**
  Rejected because it gives the wrong answer for prereleases and misses `trustpub_data` when the latest upload is a release candidate.

### 3. Share query-parameter and pagination-meta verification helpers in `openapi_contract`

[`openapi_contract`][openapi-contract] extracts two small private helpers:

1. `has_query_param(spec, path, method, name) -> bool`: resolves both path-level and operation-level `$ref` parameters (`in: "query"`).
2. `check_pagination_meta(spec, schema, path, problems)`: verifies `meta.next_page` and `meta.total` on paginated `200` responses (`GET /api/v1/crates/{name}/versions` and `GET /api/v1/trusted_publishing/github_configs`).

It also adds `check_crate_publish` for `PUT /api/v1/crates/new`, checking `200` `crate` and `warnings.{invalid_categories,invalid_badges,other}` (matching [`PublishWarnings`][publish-rs]).

- **Alternative considered: generate full Rust clients from `crates.io`'s OpenAPI spec.**
  Rejected because `crates.io` marks its OpenAPI document experimental (`version: 0.0.0`) and `verctl-registry` uses only 7 narrow endpoints; targeted contract assertions catch real schema drift with zero generated-code churn.
- **Override/disable path:** offline PR CI runs [`verify`][openapi-contract] against the committed fixture; live schema checks run only on the `#[ignore]`d `crates-io:contract` task and scheduled workflow.

## Risks and Compatibility

1. Existing wiremock tests in `crates/cli/tests/it/` match `path("/crates/{name}")` without forbidding query parameters, so adding `?include=` remains compatible with all integration mocks while unit tests in [`trustpub_only/tests.rs`][trustpub-tests] assert `query_param("include", "")` explicitly.
2. Live verification against `https://crates.io/api/openapi.json` confirmed every asserted parameter and field is already present in the live schema as of 2026-12-26.

[crates-io-blog]: https://blog.rust-lang.org/2026/12/18/crates-io-api-crate-versions/
[crates-io-openapi]: https://crates.io/api/openapi.json
[registry-lib]: ../../../../crates/registry/src/lib.rs
[index-rs]: ../../../../crates/registry/src/index.rs
[trustpub-only]: ../../../../crates/registry/src/trustpub_only.rs
[trustpub-tests]: ../../../../crates/registry/src/trustpub_only/tests.rs
[openapi-contract]: ../../../../crates/registry/src/openapi_contract.rs
[publish-rs]: ../../../../crates/registry/src/publish.rs
