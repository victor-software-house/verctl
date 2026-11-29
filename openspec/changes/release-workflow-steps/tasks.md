# Tasks

The pull request's CI verifies every lint and test task.

## 1. Workflow

- [ ] 1.1 `release.yml` has no `mise-ignored-config-paths` input, step, output or `cache_key_prefix`.
  Verify: `rg -n 'mise-ignored-config-paths|MISE_IGNORED_CONFIG_PATHS|cache_key_prefix' .github/workflows/release.yml` finds nothing, and `mise run lint:workflows` and `mise run policy` pass.
- [ ] 1.2 Each build step runs only `chmod +x`, and `mise.release.toml` puts the build first on PATH.
  Verify: with `RUNNER_TEMP` set to a folder holding a stub `verctl-build/verctl`, `MISE_ENV=release mise run ver status` and `MISE_ENV=release mise exec -- verctl release` both run the stub, and `mise run hooks:lockfile` passes with `RUNNER_TEMP` unset.
- [ ] 1.3 `assets` and `publish` set `VERCTL_TOOL` and run `mise exec ${VERCTL_TOOL:+"${VERCTL_TOOL}"} -- verctl`.
  Verify: `rg -n VERCTL_BIN .github` finds nothing.
- [ ] 1.4 The registry-token and `release sign --help` steps are gone, and the mint step checks `REGISTRY_TOKEN_SET`.
  Verify: `rg -n 'Require the registry-token|Require release sign' .github` finds nothing.

## 2. Docs and release

- [ ] 2.1 The instructions, their template and the README name no `mise-ignored-config-paths`.
  Verify: `rg -n mise-ignored-config-paths README.md src .ctl skills` finds nothing, and `operator_docs` passes in CI.
- [ ] 2.2 A `patch!` fragment names the removed `mise-ignored-config-paths` input and the profile that replaces it.
  Verify: `verctl check` passes in CI.

## 3. Proof after the merge

- [ ] 3.1 The self-release of the merge runs each job's verctl from `RUNNER_TEMP/verctl-build`.
  Verify: the release run's link, recorded here, shows `mise run ver status` and `mise exec -- verctl release` on the build.
- [ ] 3.2 A consumer run at the merge commit installs the plan's verctl and publishes through `mise exec`.
  Verify: the consumer run's link, recorded here.
- [ ] 3.3 A consumer run with `publish-new`, trusted publishing and no `registry-token` mints no token and fails in `verctl release --new` naming the secret.
  Verify: the scratch run's link, recorded here.
