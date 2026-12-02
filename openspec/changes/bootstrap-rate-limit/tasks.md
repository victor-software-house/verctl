# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Leaky bucket and IMF-fixdate parser

- [ ] 1.1 Add `verctl_core::http_date::parse_prefix` reusing `http_date::parse` and add `verctl-release/src/rate_limit.rs` implementing `Bucket` (`publish_new`, `publish_update`, `wait_before_publish`, `record_published`, `sync_empty`), with deterministic unit tests.
  Verify: PR CI `verify:test` passes `verctl-core` and `verctl-release` unit tests.
- [ ] 1.2 Update `rate_limited` in `verctl-release/src/publish.rs` to use `verctl_core::http_date::parse_prefix` and test both crates.io's current `and see` wording and legacy `or email` wording.
  Verify: PR CI `verify:test` passes `publish::tests::checked`.

## 2. Proactive pacing and batch trust in `release bootstrap`

- [ ] 2.1 Wire proactive `before_publish` / `record_published` pacing, pre-wait batch trust flushing, reactive 429 bucket sync, and fatal-stop trust flushing in `verctl-release/src/publish.rs` and `verctl-release/src/bootstrap.rs`.
  Verify: PR CI `verify:lint`, `verify:test`, and `Publish checks` pass with zero breaking API changes.

## 3. Integration tests, operator docs, and follow-up spec

- [ ] 3.1 Add unit tests for proactive pacing across a filled burst and integration tests in `verctl/tests/it/first_publish.rs` for 429 trust-and-resume and fatal-failure trust preservation.
  Verify: PR CI `verify:test` passes all unit and integration tests.
- [ ] 3.2 Update operator templates and rendered docs, add `.changeset/bootstrap-rate-limit.md` (`patch`), and queue `VER-162` (`crates-io-direct-upload`) for direct HTTP upload reading real `Retry-After` headers.
  Verify: PR CI `verify / Verify` passes all shards including `operator_docs` and `specs`.
