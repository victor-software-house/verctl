# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. `.crate` metadata extraction and `NewCrate` serialization

- [ ] 1.1 Read normalized `Cargo.toml` and optional `README` from a `.crate` tarball in `verctl-registry` and serialize `NewCrate` / `NewCrateDependency` JSON matching Cargo's registry Web API.
  Verify: unit tests compare generated `NewCrate` JSON against `cargo`'s `prepare_transmit` fixtures (renamed deps, target deps, features, optional deps, badges, README).

## 2. Typed HTTP upload client in `verctl-registry`

- [ ] 2.1 Implement `verctl_registry::publish_crate` sending `PUT <api>/crates/new` with `<le u32 json><json><le u32 tarball><tarball>` and returning typed `PublishOutcome` (`Published`, `AlreadyPublished`, `RateLimited { retry_at, retry_after }`, `ApiError`).
  Verify: wiremock tests cover `200 OK` with warnings, `429` with `Retry-After` HTTP-date and delta-seconds headers, already-published responses, and `401`/`503` errors.

## 3. Switch stock crates.io uploads in `verctl-release`

- [ ] 3.1 Run `cargo package` (keeping `--locked`, `--no-verify`, and `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` for locked workspace siblings) then call `verctl_registry::publish_crate`, feeding real `Retry-After` timestamps into `rate_limit::Bucket::sync_empty`.
  Verify: `verctl/tests/it/first_publish.rs` and `publish.rs` integration tests prove zero stderr parsing on `429` and full end-to-end upload parity.
- [ ] 3.2 Prove a real upload against `https://staging.crates.io/api/v1`, update operator docs, and remove the `verctl-release` stderr 429 fallback for stock crates.io uploads.
  Verify: staging release proof passes and PR CI `verify / Verify` passes all shards.
