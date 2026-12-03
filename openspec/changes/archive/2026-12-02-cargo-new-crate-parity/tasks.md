# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Offline Cargo `NewCrate` parity integration test

- [x] 1.1 Build a rich multi-feature fixture workspace and local `wiremock` sparse registry in `verctl/tests/it/` that captures the `NewCrate` JSON real `cargo publish --no-verify` transmits.
  Verify: test runs offline in under 2 seconds in PR CI `verify:test`.
- [x] 1.2 Decode Cargo's captured `NewCrate` JSON, normalize `deps` ordering, and assert field-for-field equality with `verctl_registry::publish::read_new_crate` on the same fixture.
  Verify: PR CI `verify / Verify` passes all shards.
