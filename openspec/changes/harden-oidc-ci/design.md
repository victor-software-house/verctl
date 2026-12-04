# Design: OIDC-only crates.io CI and opt-in static registry tokens

## Decision 1: Auto-enable crates.io OIDC from `status --github-output`

`verctl status --github-output` writes `crates-io=true` when any declared package has an upload whose registry check is `Check::CratesIo`, and `crates-io=false` otherwise.
The `plan` job exports `crates-io` as a job output.
In `release.yml`, `crates-io-trusted-publishing` stays a boolean input and changes its default from `false` to `true`.
The OIDC mint step runs when `inputs.crates-io-trusted-publishing && needs.plan.outputs.crates-io == 'true'`.

- Alternative considered: changing `crates-io-trusted-publishing` from `boolean` to `string` with an `"auto"` default.
  Rejected because GitHub Actions rejects existing callers passing YAML boolean `crates-io-trusted-publishing: true` against a `string` input.
- Alternative considered: removing `crates-io-trusted-publishing` altogether.
  Rejected because callers already pass `crates-io-trusted-publishing: true`, and keeping the boolean input preserves back-compatibility while providing an explicit disable path (`crates-io-trusted-publishing: false`).
- Public override and disable path: callers omit the input for automatic detection from `plan`, pass `crates-io-trusted-publishing: true` for identical behavior, or pass `crates-io-trusted-publishing: false` to skip the OIDC mint step.
- Version skew guard: when `steps.plan.outputs.crates-io` is empty, `plan` fails before `assets` or `publish` and instructs the caller to pin a newer `verctl` alongside the workflow ref.
- Staging resilience: the OIDC mint step sets `continue-on-error: true` so a repository whose planned crates are all new (with no trusted publisher registered yet) still reaches `Publish` and stages the mutable draft Release.

## Decision 2: Remove `publish-new` from `release.yml` and always stage missing crates

crates.io OIDC trusted publishing cannot create a crate, so new crates belong in local `verctl release bootstrap` rather than long-lived CI secrets.
`release.yml` removes the `publish-new` input, stops setting `VERCTL_NEW` in `plan` and `publish`, and always sets `VERCTL_STAGE_MISSING: "true"` in `publish`.
When a version commit introduces missing crates, CI stages the mutable draft Release and all declared assets, exits zero with `awaiting-bootstrap`, and skips `propose` until an operator runs `verctl release bootstrap` locally.

- Alternative considered: deprecating `publish-new` with a warning while leaving it functional.
  Rejected because keeping CI crate creation enabled continues to normalize storing long-lived publish tokens in GitHub Actions secrets.
- Public override and disable path: there is no CI override for crates.io crate creation; operators run `verctl release bootstrap` or `verctl release --new` locally with `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN`.

## Decision 3: Gate non-crates.io `VERCTL_REGISTRY_TOKEN` in `verctl release`

Non-crates.io registries (such as private Cargo registries or package managers without OIDC support) may still require a static token.
`verctl release` adds a long-only `--allow-static-registry-token` flag (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN`, default `false`), and `release.yml` adds a matching boolean input `allow-static-registry-token` defaulting to `false`.
The `Publish` step passes `VERCTL_ALLOW_STATIC_REGISTRY_TOKEN: ${{ inputs.allow-static-registry-token }}` and `VERCTL_REGISTRY_TOKEN: ${{ secrets.registry-token }}` directly to `verctl release`, avoiding duplicated shell guard steps in YAML.

- Alternative considered: guarding static tokens with shell `echo "::error::..."` steps inside `release.yml`.
  Rejected because `verctl release` already owns token validation for both workflow and direct CLI callers, and keeping policy in Rust avoids shell guards and workflow-policy exemptions.
- Public override and disable path: default is disabled (`allow-static-registry-token: false`); non-crates.io callers opt in with `allow-static-registry-token: true` and `secrets.registry-token` (or `--allow-static-registry-token` directly).

## Decision 4: Enforce all CI token rules inside `verctl` and verify `release.yml` via OPA/Rego

Enforcing token rules inside `verctl` protects both `release.yml` and hand-written workflows.
`verctl-core::env::in_ci()` detects CI from `GITHUB_ACTIONS=true` or a truthy `CI` environment variable (non-empty and not `"false"` or `"0"`).
Inside `verctl`:

1. `verctl release --new` and `verctl release bootstrap` fail before checking tokens or making any network call whenever `in_ci()` is true.
2. When `in_ci()` is true and `registry_token` carries a static `VERCTL_REGISTRY_TOKEN`, `verctl release` fails before any history fetch, proof, or upload if any configured package uploads to crates.io (`Check::CratesIo`), even when `--allow-static-registry-token` is set.
3. For non-crates.io registries (`Check::Query` or `Check::Unchecked`), `verctl release` in CI refuses `VERCTL_REGISTRY_TOKEN` unless `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN=true`) is set; local runs (outside CI) remain unchanged.
4. Structural workflow invariants for `release.yml` live in `policy/github_workflows.rego` with Conftest unit tests (`policy/github_workflows_test.rego`) rather than raw YAML string checks in Rust integration tests.

- Alternative considered: guarding only `crates-io` direct uploads inside `upload.rs`.
  Rejected because failing after drafts and asset uploads leaves half-started release state on GitHub; refusing before any write prevents wasted work and catches misconfigured workflows even when nothing is pending to release.
- Public override and disable path: CI runs targeting crates.io use `VERCTL_TRUSTED_PUBLISHING_TOKEN` (OIDC); non-crates.io registries are unaffected; local runs unset `CI` and `GITHUB_ACTIONS`.
