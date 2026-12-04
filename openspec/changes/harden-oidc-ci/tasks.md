# Tasks

- [x] 1. Add `in_ci` and `in_ci_from` helpers in `verctl-core::env` and `RegistryToken::uses_static_secret` in `verctl-core::registry_token`, with unit tests.
  Verify: unit tests in `verctl-core` pass in CI (`verify:test`).
- [x] 2. Add `publish::has_crates_io_uploads` and refuse `VERCTL_REGISTRY_TOKEN` for crates.io uploads plus `--new` and `bootstrap` when `in_ci()` is true.
  Verify: new integration tests in `crates/verctl/tests/it/first_publish.rs` pass in CI (`verify:test`).
- [x] 3. Emit `crates-io=<bool>` in `verctl status --github-output` and update status output tests.
  Verify: integration tests in `crates/verctl/tests/it/status.rs` pass in CI (`verify:test`).
- [x] 4. Harden `.github/workflows/release.yml`, `.github/workflow-policy/config.yaml`, and `examples/workflows/release.yml`: remove `publish-new`, auto-enable crates.io OIDC from `plan`, always set `VERCTL_STAGE_MISSING: "true"`, and gate non-crates.io `secrets.registry-token` behind `allow-static-registry-token: true`.
  Verify: workflow policy, actionlint, and `the_bootstrap_flag_and_input_are_gone` pass in CI (`verify:lint`, `verify:test`, `Static checks`).
- [x] 5. Update `.ctl/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`, `.ctl/operator/instructions.md.jinja`, `crates/verctl/src/instructions.md`, `README.md`, and add breaking-patch changeset `.changeset/harden-oidc-ci.md`.
  Verify: `operator_docs` test, `verify:lint`, `verify:test`, `verify:doc`, `verify:features`, `Semver check`, and `Package check` pass in CI.
