---
verctl: patch!
---

Harden CI publishing to OIDC-only for crates.io and explicit opt-in for non-crates.io static registry tokens:

- `verctl status --github-output` now emits `crates-io=true` or `crates-io=false` based on whether any configured package uploads to crates.io.
- `.github/workflows/release.yml` defaults `crates-io-trusted-publishing` to `true`, runs crates.io OIDC automatically with `continue-on-error: true` whenever `plan` reports `crates-io=true`, and fails fast in `plan` if an older pinned `verctl` omits `crates-io`.
- `.github/workflows/release.yml` removes the `publish-new` input, drops `VERCTL_NEW`, and always sets `VERCTL_STAGE_MISSING: "true"` so missing crates stage into the mutable draft Release for local `verctl release bootstrap`.
- `.github/workflows/release.yml` adds `allow-static-registry-token` (default `false`) and forwards `VERCTL_ALLOW_STATIC_REGISTRY_TOKEN` and `VERCTL_REGISTRY_TOKEN` to `verctl release`.
- `verctl release` adds `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN`), refuses `VERCTL_REGISTRY_TOKEN` for crates.io uploads in CI (`CI` or `GITHUB_ACTIONS`), refuses `VERCTL_REGISTRY_TOKEN` for non-crates.io registries in CI without `--allow-static-registry-token`, and refuses `--new` and `bootstrap` in CI before making any network call.
