# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. HTTP-date parser and 429 extraction

- [ ] 1.1 Add `verctl-release/src/http_date.rs` with `parse_http_date` and unit tests covering RFC 2822 / IMF-fixdate timestamps and invalid inputs.
  Verify: PR CI `verify:test` passes `verctl-release` unit tests.
- [ ] 1.2 Update `rate_limited` in `verctl-release/src/publish.rs` to strip `" and see"` beside `" or email"` and add a unit test with crates.io's current 429 wording.
  Verify: PR CI `verify:test` passes `publish::tests::checked`.

## 2. Bootstrap trust-and-wait loop

- [ ] 2.1 Add `OnRateLimit` and `run_pending_with_rate_limit` in `verctl-release/src/publish.rs` so `bootstrap` trusts created crates before sleeping on `429` or stopping on any error, waits until `retry_after + 5s`, and retries the rate-limited upload.
  Verify: PR CI `verify:lint` and `verify:test` pass.
- [ ] 2.2 Wire `OnRateLimit::TrustAndWait` in `verctl-release/src/bootstrap.rs`, keep `publish::run_pending` fail-fast and semver-compatible, and merge all batch trust rows into the returned report.
  Verify: PR CI `Publish checks` passes `cargo-semver-checks` and `cargo package`.

## 3. Integration tests, operator docs, and changeset

- [ ] 3.1 Add integration tests in `verctl/tests/it/first_publish.rs` for 429 trust-and-resume and partial-failure trust preservation.
  Verify: PR CI `verify:test` passes `verctl/tests/it/first_publish.rs`.
- [ ] 3.2 Update operator templates and rendered docs (`.ctl/operator/instructions.md.jinja`, `verctl/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`) and add `.changeset/bootstrap-rate-limit.md` (`patch`).
  Verify: PR CI `verify / Verify` passes all shards including `operator_docs`.
