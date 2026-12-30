# Comply with crates.io 2027-02-01 crate versions API and expand OpenAPI contract

## Motivation

On 2027-02-01, [crates.io][crates-io-blog] changes two REST endpoints that [`verctl-registry`][registry-lib] calls:

1. `GET /api/v1/crates/{name}` stops returning `versions`, `keywords`, and `categories` by default (`null` at top level and inside `crate`), and rejects `?include=versions` and `?include=full` with HTTP `400`.
2. `GET /api/v1/crates/{name}/versions` always paginates, defaulting to 10 versions per page (`per_page` max 100, follow `meta.next_page`).

Today [`crates_io_trustpub_only`][trustpub-only] sends bare `GET /api/v1/crates/{name}` with no `include` parameter.
On `verctl` (113 versions), bare `GET /api/v1/crates/verctl` sends 190,076 bytes.
Adding `?include=` drops the body to 961 bytes (198x smaller) and matches the 2027-02-01 null fields.

Separately, [`openapi_contract`][openapi-contract] misses several REST expectations `verctl-registry` depends on in production:

1. `GET /api/v1/crates/{name}` does not assert the `include` query parameter.
2. `GET /api/v1/crates/{name}/versions` does not assert the `per_page` or `sort` query parameters or the `meta.next_page` and `meta.total` pagination fields.
3. `GET /api/v1/trusted_publishing/github_configs` does not assert `meta.next_page` and `meta.total`, which [`list_github_config_pages`][trustpub-only] requires.
4. `PUT /api/v1/crates/new` (`crate` and `warnings` fields consumed by [`publish`][publish-rs]) is not verified at all.

This change belongs to [VER-202][tasks].

## Changes

1. Update [`crates_io_trustpub_only`][trustpub-only] to request `GET <base>/crates/{name}?include=` so it transfers only the core `crate` object today and matches the post-2027-02-01 response shape.
2. Expand [`openapi_contract::verify`][openapi-contract] with a shared `has_query_param` helper to validate:
   - `include` query parameter on `GET /api/v1/crates/{name}`;
   - `per_page` and `sort` query parameters plus `meta.next_page` and `meta.total` on `GET /api/v1/crates/{name}/versions`;
   - `meta.next_page` and `meta.total` on `GET /api/v1/trusted_publishing/github_configs`;
   - `PUT /api/v1/crates/new` `200` response `crate` and `warnings` (`invalid_categories`, `invalid_badges`, `other`).
3. Update unit tests and [the offline OpenAPI fixture][openapi-sample] to check `query_param("include", "")` and `null` `versions`, `keywords`, and `categories`.
   Cover paginated `/versions` responses with non-null `meta.next_page`, empty `versions`, and drift errors for each new check.

## Capabilities

### Modified Capabilities

- [`crates-io-openapi-contract`][spec-contract]: cover `include`, `per_page`, `sort`, pagination `meta` fields, and `PUT /api/v1/crates/new`.
- [`release-checks`][spec-checks]: read `crate.trustpub_only` from `GET /api/v1/crates/{name}?include=` without fetching crate versions, keywords, or categories.

## Impact

1. [`crates/registry/src/trustpub_only.rs`][trustpub-only] and [`crates/registry/src/trustpub_only/tests.rs`][trustpub-tests].
2. [`crates/registry/src/openapi_contract.rs`][openapi-contract], [`crates/registry/src/openapi_contract/tests.rs`][openapi-tests], and [`crates/registry/tests/fixtures/crates_io_openapi_sample.json`][openapi-sample].
3. [`crates/registry/src/tests.rs`][registry-tests] (paginated `/versions` coverage).
4. Linked queue row: [VER-202][tasks].

[crates-io-blog]: https://blog.rust-lang.org/2026/12/18/crates-io-api-crate-versions/
[registry-lib]: ../../../../crates/registry/src/lib.rs
[trustpub-only]: ../../../../crates/registry/src/trustpub_only.rs
[trustpub-tests]: ../../../../crates/registry/src/trustpub_only/tests.rs
[openapi-contract]: ../../../../crates/registry/src/openapi_contract.rs
[openapi-tests]: ../../../../crates/registry/src/openapi_contract/tests.rs
[openapi-sample]: ../../../../crates/registry/tests/fixtures/crates_io_openapi_sample.json
[publish-rs]: ../../../../crates/registry/src/publish.rs
[registry-tests]: ../../../../crates/registry/src/tests.rs
[spec-contract]: specs/crates-io-openapi-contract/spec.md
[spec-checks]: specs/release-checks/spec.md
[tasks]: ../../../../tasks.yaml
