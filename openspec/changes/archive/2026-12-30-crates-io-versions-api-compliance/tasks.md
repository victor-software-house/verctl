# Tasks: crates.io 2027-02-01 API compliance and OpenAPI contract expansion

Tracked as [VER-202][tasks].

## 1. Minimal crate metadata request and post-2027-02-01 fixtures

- [x] 1.1 Update [`crates_io_trustpub_only`][trustpub-only] to request `GET <base>/crates/{name}?include=` and document why `?include=` avoids unused `versions`, `keywords`, and `categories` payloads.
  Verify: CI `verify:test` passes [`trustpub_only/tests.rs`][trustpub-tests] asserting `query_param("include", "")` against a payload containing `"versions": null, "keywords": null, "categories": null` at both top level and inside `crate`.
  2026-12-30 UTC: Shipped in [PR #668][pr-668] ([`11739aec`][commit-11739aec]).
- [x] 1.2 Expand [`crates/registry/src/tests.rs`][registry-tests] to cover `crates_io_newest_trust` with paginated responses (`"meta": {"total": 12, "next_page": "?page=2"}`) and empty `"versions": []`.
  Verify: CI `verify:test` passes `crates_io_newest_trust` tests with zero failures.
  2026-12-30 UTC: Shipped in [PR #668][pr-668] ([`11739aec`][commit-11739aec]).

## 2. Expand crates.io OpenAPI 3.1 contract verification

- [x] 2.1 Refactor query-parameter lookup in [`openapi_contract.rs`][openapi-contract] into `has_query_param` and add `check_pagination_meta` plus `check_crate_publish`.
  Verify: [`openapi_contract::verify`][openapi-contract] checks `include` on `GET /api/v1/crates/{name}`, `per_page`/`sort`/`meta.{next_page,total}` on `GET /api/v1/crates/{name}/versions`, `meta.{next_page,total}` on `GET /api/v1/trusted_publishing/github_configs`, and `crate`/`warnings.{invalid_categories,invalid_badges,other}` on `PUT /api/v1/crates/new`.
  2026-12-30 UTC: Shipped in [PR #668][pr-668] ([`11739aec`][commit-11739aec]) and refined in [PR #670][pr-670] ([`c8357e5d`][commit-c8357e5d]).
- [x] 2.2 Update [the offline OpenAPI fixture][openapi-sample] and [`openapi_contract/tests.rs`][openapi-tests] with snapshot drift tests covering each new check.
  Verify: CI `verify` (including `verify:lint`, `verify:test`, `verify:doc`, `verify:coverage`) passes on the pushed commit, and live `crates-io:contract` check passes against `https://crates.io/api/openapi.json`.
  2026-12-30 UTC: Shipped in [PR #668][pr-668] ([`11739aec`][commit-11739aec]) and [PR #670][pr-670] ([`c8357e5d`][commit-c8357e5d]).

## 3. Release hygiene

- [x] 3.1 Add a patch changeset fragment under `.changeset/` summarizing the `?include=` optimization and expanded crates.io OpenAPI contract coverage.
  Verify: CI `verify:static` (`ver check fragments`) and `Verify` pass cleanly.
  2026-12-30 UTC: Shipped in [PR #668][pr-668] and released in `v0.10.0-rc.21`.

[tasks]: ../../../../tasks.yaml
[trustpub-only]: ../../../../crates/registry/src/trustpub_only.rs
[trustpub-tests]: ../../../../crates/registry/src/trustpub_only/tests.rs
[registry-tests]: ../../../../crates/registry/src/tests.rs
[openapi-contract]: ../../../../crates/registry/src/openapi_contract.rs
[openapi-tests]: ../../../../crates/registry/src/openapi_contract/tests.rs
[openapi-sample]: ../../../../crates/registry/tests/fixtures/crates_io_openapi_sample.json
[pr-668]: https://github.com/victor-software-house/verctl/pull/668
[commit-11739aec]: https://github.com/victor-software-house/verctl/commit/11739aec
[pr-670]: https://github.com/victor-software-house/verctl/pull/670
[commit-c8357e5d]: https://github.com/victor-software-house/verctl/commit/c8357e5d
