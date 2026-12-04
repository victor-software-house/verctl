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
- Version skew guard: when `needs.plan.outputs.crates-io` is empty, `publish` fails before minting or publishing and instructs the caller to pin a newer `verctl` alongside the workflow ref.

## Decision 2: Remove `publish-new` from `release.yml` and always stage missing crates

crates.io OIDC trusted publishing cannot create a crate, so new crates belong in local `verctl release bootstrap` rather than long-lived CI secrets.
`release.yml` removes the `publish-new` input, stops setting `VERCTL_NEW` in `plan` and `publish`, and always sets `VERCTL_STAGE_MISSING: "true"` in `publish`.
When a version commit introduces missing crates, CI stages the mutable draft Release and all declared assets, exits zero with `awaiting-bootstrap`, and skips `propose` until an operator runs `verctl release bootstrap` locally.

- Alternative considered: deprecating `publish-new` with a warning while leaving it functional.
  Rejected because keeping CI crate creation enabled continues to normalize storing long-lived publish tokens in GitHub Actions secrets.
- Public override and disable path: there is no CI override for crates.io crate creation; operators run `verctl release bootstrap` or `verctl release --new` locally with `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN`.

## Decision 3: Gate non-crates.io `secrets.registry-token` behind `allow-static-registry-token: true`

Non-crates.io registries (such as private Cargo registries or package managers without OIDC support) may still require a static token.
`release.yml` adds a boolean input `allow-static-registry-token` defaulting to `false`.
In `publish`, two fail-fast guard steps run before OIDC minting and `Publish`:

1. If `secrets.registry-token` is set and `needs.plan.outputs.crates-io == 'true'`, fail naming OIDC trusted publishing and local `verctl release bootstrap`.
2. If `secrets.registry-token` is set, `crates-io != 'true'`, and `allow-static-registry-token` is `false`, fail naming `allow-static-registry-token: true`.

The `Publish` step sets `VERCTL_REGISTRY_TOKEN` only when `inputs.allow-static-registry-token` is `true`.

- Alternative considered: allowing `secrets.registry-token` implicitly whenever `crates-io` is `false`.
  Rejected because static credentials in CI must never be enabled by default and must require an explicit opt-in at the workflow call site.
- Public override and disable path: default is disabled (`allow-static-registry-token: false`); non-crates.io callers opt in with `allow-static-registry-token: true` and `secrets.registry-token`.

## Decision 4: Enforce the CI crates.io refusal inside `verctl`

Enforcing the rule only in `release.yml` leaves hand-written workflows and direct `verctl release` calls unprotected.
`verctl-core::env::in_ci()` detects CI from `GITHUB_ACTIONS=true` or a truthy `CI` environment variable (non-empty and not `"false"` or `"0"`).
Inside `verctl`:

1. `verctl release --new` and `verctl release bootstrap` fail before checking tokens or making any network call whenever `in_ci()` is true.
2. `publish::run_pending_with_burst` fails before history fetches, proofs, or uploads whenever `in_ci()` is true, `registry_token` carries a static `VERCTL_REGISTRY_TOKEN`, and the plan contains any `Check::CratesIo` upload.
3. Static `VERCTL_REGISTRY_TOKEN` uploads for non-crates.io registries (`Check::Query` or `Check::Unchecked`) remain permitted in CI, and local runs (outside CI) remain unchanged.

- Alternative considered: guarding only `crates-io` direct uploads inside `upload.rs`.
  Rejected because failing after drafts and asset uploads leaves half-started release state on GitHub; refusing before any write prevents wasted work and catches misconfigured workflows even when nothing is pending to release.
- Public override and disable path: CI runs targeting crates.io use `VERCTL_TRUSTED_PUBLISHING_TOKEN` (OIDC); non-crates.io registries are unaffected; local runs unset `CI` and `GITHUB_ACTIONS`.
