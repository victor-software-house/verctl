# Harden CI publishing to OIDC-only for crates.io and opt-in static tokens

Queue row: `VER-175`

## Motivation

`release.yml` currently defaults `crates-io-trusted-publishing` to `false`, exposes a `publish-new` input that accepts a long-lived `registry-token` secret for creating crates from CI, and forwards `secrets.registry-token` into `VERCTL_REGISTRY_TOKEN` without any explicit opt-in.
That configuration invites three mistakes:

1. A crates.io caller that omits `crates-io-trusted-publishing: true` skips OIDC trusted publishing and falls back to static API tokens or fails.
2. Any workflow can store a long-lived `CARGO_REGISTRY_TOKEN` in GitHub Actions secrets and pass `publish-new: true` or `registry-token` instead of using OIDC trusted publishing in CI and local `verctl release bootstrap` for new crates.
3. Non-crates.io registries that still need a static `registry-token` share the same silent secret path as crates.io with no explicit opt-in guard.

## Changes

1. Emit `crates-io=true` or `crates-io=false` from `verctl status --github-output` based on whether any configured package uploads to crates.io.
2. Default `crates-io-trusted-publishing` to `true` in `.github/workflows/release.yml`, gate the OIDC mint step on `inputs.crates-io-trusted-publishing && needs.plan.outputs.crates-io == 'true'` with `continue-on-error: true`, and fail fast in `plan` when an older pinned `verctl` omits the `crates-io` output.
3. Remove `publish-new` from `.github/workflows/release.yml`, drop `VERCTL_NEW` from `plan` and `publish`, and always run `publish` with `VERCTL_STAGE_MISSING: "true"` so new crates stage their draft Release and assets for local `verctl release bootstrap`.
4. Add `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN`) to `verctl release` and `allow-static-registry-token` (boolean, default `false`) to `.github/workflows/release.yml`, forwarding `VERCTL_ALLOW_STATIC_REGISTRY_TOKEN` and `VERCTL_REGISTRY_TOKEN` to `verctl release`.
5. Inside `verctl`, refuse `VERCTL_REGISTRY_TOKEN` for crates.io uploads in CI and require `--allow-static-registry-token` for non-crates.io static tokens in CI.
   Refuse `--new` and `bootstrap` in CI, while keeping local `verctl release bootstrap` and opted-in non-crates.io static tokens working.
6. Enforce the reusable `release.yml` contract structurally in `policy/github_workflows.rego` with Conftest unit tests, and update operator templates, committed renders (`skills/verctl/SKILL.md`, `crates/verctl/src/instructions.md`), `README.md`, `examples/workflows/release.yml`, workflow-policy exceptions, and tests.
