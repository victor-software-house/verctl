---
verctl: patch!
---

Harden CI publishing to OIDC-only for crates.io and explicit opt-in for non-crates.io static registry tokens:

- `verctl status --github-output` now emits `crates-io=true` or `crates-io=false` based on whether any configured package uploads to crates.io.
- `.github/workflows/release.yml` defaults `crates-io-trusted-publishing` to `true` and runs crates.io OIDC automatically whenever `plan` reports `crates-io=true`.
- `.github/workflows/release.yml` removes the `publish-new` input, drops `VERCTL_NEW`, and always sets `VERCTL_STAGE_MISSING: "true"` so missing crates stage into the mutable draft Release for local `verctl release bootstrap`.
- `.github/workflows/release.yml` adds `allow-static-registry-token` (default `false`), refuses `secrets.registry-token` for crates.io packages or without explicit opt-in, and forwards `VERCTL_REGISTRY_TOKEN` only when `allow-static-registry-token: true`.
- `verctl release` refuses `VERCTL_REGISTRY_TOKEN` for crates.io uploads in CI (`CI` or `GITHUB_ACTIONS`) and refuses `--new` and `bootstrap` in CI before making any network call, while keeping local `verctl release bootstrap` and non-crates.io CI static tokens working.
