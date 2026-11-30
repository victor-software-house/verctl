# Tasks

The pull request's CI verifies every compile, format, lint, and test task.

## 1. Configuration

- [ ] 1.1 `packslip` parses as a mapping of `manifest`, `attest` and `pubkey`, and the path form fails with the mapping in its message.
  Verify: the `config` packslip tests pass in CI, including the path form, an unknown mode, an empty mapping and a blank public key.
- [ ] 1.2 A target's `packslip` table is kept unread, and a `path` key fails the load.
  Verify: the `config` target-table tests pass in CI.
- [ ] 1.3 `assets.generated` writes each file from its command and packs it, compiled and prebuilt, and refuses an absolute path, a `..` component and a repeated path.
  Verify: the `assets` generated tests pass in CI, listing the tarball with `tar`.

## 2. Signing

- [ ] 2.1 `release packslip` replaces `release sign`, and no file names `release sign` afterwards.
  Verify: the `packslip` tests pass in CI against a mocked API, comparing the written release.toml and each argv with `indoc!` text in `assert_eq!`; `rg -w 'release sign' src tests .github actions examples tasks .ctl` finds nothing.
- [ ] 2.2 The `uploaded` output is gone from the plan and its readers.
  Verify: the `status` snapshots pass in CI, and `rg -w uploaded src tests .github` finds no plan output.

## 3. Workflow

- [ ] 3.1 `publish` runs the attest step when `attest` is `true` and `mise run ver release packslip`, with no `jdx/packslip` step.
  Each asset job attests its tarball when `attest` is `link`, and both jobs request `attestations: write`.
  Verify: `mise run lint:workflows` and `mise run lint:workflow-policy` pass in CI.
- [ ] 3.2 `actions/packslip` runs the same two steps from `env:`.
  Verify: the action lint passes in CI.
- [ ] 3.3 `mise.release.toml` installs packslip for verctl's own lane, and `.ctl/ver.yaml` takes the mapping and the usage spec under `assets.generated`.
  Verify: the release run after merge publishes `packslip.sigstore.json`, and `packslip verify` accepts it.
- [ ] 3.4 Each target sets its minimum, read from the built binary in CI.
  macOS takes `minos` from `otool -l`, and Linux takes the highest `GLIBC_` symbol version from `objdump -T`.
  Verify: the bundle of the release run after merge records each minimum and the spec.

## 4. Consumers

- [ ] 4.1 mise installs and locks the release on every declared target, completes the first TAB in bash, zsh and fish, and installs the usage spec and the skill.
  Verify: a workflow whose matrix comes from the plan's asset targets runs `mise use`, `mise lock` for every target platform, a TAB through a pseudo-terminal in each shell, and `mise skills ls`.

## 5. Docs

- [ ] 5.1 The instructions, the skill, the README, `examples/ver.yaml` and `examples/workflows/release.yml` describe the mapping, the per-target table, `assets.generated`, `release packslip` and `actions/packslip`.
  Verify: `cargo test operator_docs` passes in CI.
