# Proposal: Stage draft Release when crates await first-publish bootstrap

## Why

When a repository adds new crates to a workspace and merges its Version PR, `release.yml` runs with OIDC trusted publishing and no long-lived `publish-new` token.
Today `release / Publish` fails red at the release proof before opening the draft Release, discarding the CI-built tarballs and signed `packslip.sigstore.json` that the workflow already produced.

## What Changes

- Add `--stage-missing` (`VERCTL_STAGE_MISSING`, default `false`) to `verctl release`.
- When `--stage-missing` is set and the only release-proof failures are crates missing from crates.io, open or reuse the mutable draft Release at `HEAD` and upload all declared assets and signed `packslip.sigstore.json` into it.
  Publish no crates, create no tag, return `Outcome::AwaitingBootstrap`, and exit 0.
- Keep the draft Release body as plain changelog notes with no synthetic marker, so a subsequent local `verctl release bootstrap` creates the missing crates, registers OIDC trusted publishing, and publishes that exact draft into the one immutable Release and tag.
- Write a Markdown job summary to `$GITHUB_STEP_SUMMARY` when running in GitHub Actions, and add `--github-output` (`VERCTL_GITHUB_OUTPUT`) on `verctl release` emitting `staged=true|false` so `release.yml` skips `propose` and emits a workflow notice while awaiting bootstrap.

## Capabilities

### Modified Capabilities

- `first-publish`: Allow `verctl release --stage-missing` to stage CI-built and signed assets on the mutable draft Release when crates await first-publish bootstrap, without publishing crates or creating a tag.

## Impact

- `verctl-release/src/registry_check.rs`, `verctl-release/src/publish.rs`, `verctl-release/src/bootstrap.rs`
- `verctl/src/cli.rs`, `verctl/src/main.rs`, `verctl/src/presentation.rs`
- `.github/workflows/release.yml`, operator templates/docs, tests, and [`tasks.yaml`][ledger].

[ledger]: ../../../../tasks.yaml
