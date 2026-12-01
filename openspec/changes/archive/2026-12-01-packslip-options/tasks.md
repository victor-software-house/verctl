# Tasks

The pull request's CI verifies every compile, format, lint, and test task.

## 1. Configuration

- [x] 1.1 `packslip` parses as a mapping of `manifest`, `attest` and `pubkey`, and the path form fails with the mapping in its message.
  Verify: the `config` packslip tests pass in CI, including the path form, an unknown mode, an empty mapping and a blank public key.
  - 2026-11-30 (UTC): the `config` packslip tests passed in [CI][verify-454] for 2ca8b2e.
- [x] 1.2 A target's `packslip` table is kept unread, and a `path` key fails the load.
  Verify: the `config` target-table tests pass in CI.
  - 2026-11-30 (UTC): the `config` target-table tests passed in [CI][verify-454] for 2ca8b2e.
- [x] 1.3 `assets.generated` writes each file from its command and packs it, compiled and prebuilt, and refuses an absolute path, a `..` component and a repeated path.
  Verify: the `assets` generated tests pass in CI, listing the tarball with `tar`.
  - 2026-11-30 (UTC): the `assets` generated tests passed in [CI][verify-454] for 2ca8b2e, and every tarball of [v0.8.6-rc.16][rc16] contains `share/usage/verctl.kdl`.

## 2. Signing

- [x] 2.1 `release packslip` replaces `release sign`, and no file names `release sign` afterwards.
  Verify: the `packslip` tests pass in CI against a mocked API, comparing the written release.toml and each argv with `indoc!` text in `assert_eq!`; `rg -w 'release sign' src tests .github actions examples tasks .ctl` finds nothing.
  - 2026-11-30 (UTC): the `packslip` tests passed in [CI][verify-454] for 2ca8b2e, and after [#454][pr-454] merged, the `rg` check finds nothing on main.
- [x] 2.2 The `uploaded` output is gone from the plan and its readers.
  Verify: the `status` snapshots pass in CI, and `rg -w uploaded src tests .github` finds no plan output.
  - 2026-11-30 (UTC): the `status` tests passed in [CI][verify-454] for 2ca8b2e, and `rg -w uploaded src tests .github` finds no plan output on main.

## 3. Workflow

- [x] 3.1 `publish` runs the attest step when `attest` is `true` and `mise run ver release packslip`, with no `jdx/packslip` step.
  Each asset job attests its tarball when `attest` is `link`, and both jobs request `attestations: write`.
  Verify: `mise run lint:workflows` and `mise run lint:workflow-policy` pass in CI.
  - 2026-11-30 (UTC): both lints passed in [CI][verify-454] for 2ca8b2e, and the [release run][release-run] attested and signed in `publish`.
- [x] 3.2 `actions/packslip` runs the same two steps from `env:`.
  Verify: the action lint passes in CI.
  - 2026-11-30 (UTC): the action lint passed in [CI][verify-454] for 2ca8b2e. No hand-written workflow has run the action yet.
- [x] 3.3 `mise.release.toml` installs packslip for verctl's own lane, and `.ctl/ver.yaml` takes the mapping and the usage spec under `assets.generated`.
  Verify: the release run after merge publishes `packslip.sigstore.json`, and `packslip verify` accepts it.
  - 2026-11-30 (UTC): the [release run][release-run] published `packslip.sigstore.json` on [v0.8.6-rc.16][rc16]. `packslip verify --json` 1.11.5 accepted it: keyless through GitHub Actions, source repository `victor-software-house/verctl`, provenance linked, five artifacts with their libc, and the completion, skill and cli-spec resources.
- [x] 3.4 Each target sets its minimum, read from the built binary in CI.
  macOS takes `minos` from `otool -l`, and Linux takes the highest `GLIBC_` symbol version from `objdump -T`.
  Verify: the bundle of the release run after merge records each minimum and the spec.
  - 2026-11-30 (UTC), measured on the [v0.8.6-rc.16][rc16] tarballs that CI built: `otool -l` gives `minos 11.0` for macOS arm64, and `llvm-objdump -T` gives `GLIBC_2.39` as the highest version for linux x64 and arm64. The musl builds load no shared library, so they set no minimum. `.ctl/ver.yaml` now sets these values; the next release's bundle proves the verify clause.
  - 2026-12-01 (UTC): verified on [v0.8.6-rc.17][rc17]'s `packslip.sigstore.json` from [Self-release][rc17-release]: `macos_arm64` records `requires.os_min: "11.0"`, `linux_x64` and `linux_arm64` record `requires.glibc_min: "2.39"`, both musl tarballs set no minimum, and `resources` includes the `cli-spec` at `share/usage/verctl.kdl`.

## 4. Consumers

- [x] 4.1 mise installs and locks the release on every declared target, completes the first TAB in bash, zsh and fish, and installs the usage spec and the skill.
  Verify: a workflow whose matrix comes from the plan's asset targets runs `mise use`, `mise lock` for every target platform, a TAB through a pseudo-terminal in each shell, and `mise skills ls`.
  - 2026-11-30 (UTC): the [consumers run][consumers-run] for 7d5da8a passed on all five targets of [v0.8.6-rc.16][rc16].
    Each installed, locked, listed the verbs on the first Tab in three shells, and found the skill and the usage spec.
    macOS checks Homebrew's bash, because the first Tab in its bash 3.2 lists no verb.
  - 2026-12-01 (UTC): [Consumers][rc17-consumers] triggered by [Self-release][rc17-release] passed on all five targets of [v0.8.6-rc.17][rc17].

## 5. Docs

- [x] 5.1 The instructions, the skill, the README, `examples/ver.yaml` and `examples/workflows/release.yml` describe the mapping, the per-target table, `assets.generated`, `release packslip` and `actions/packslip`.
  Verify: `cargo test operator_docs` passes in CI.
  - 2026-11-30 (UTC): `operator_docs` passed in [CI][verify-454] for 2ca8b2e.

[verify-454]: https://github.com/victor-software-house/verctl/actions/runs/46417603277/job/141845243510
[pr-454]: https://github.com/victor-software-house/verctl/pull/454
[release-run]: https://github.com/victor-software-house/verctl/actions/runs/46426353853
[rc16]: https://github.com/victor-software-house/verctl/releases/tag/v0.8.6-rc.16
[consumers-run]: https://github.com/victor-software-house/verctl/actions/runs/46437685040
[rc17]: https://github.com/victor-software-house/verctl/releases/tag/v0.8.6-rc.17
[rc17-release]: https://github.com/victor-software-house/verctl/actions/runs/46669794346
[rc17-consumers]: https://github.com/victor-software-house/verctl/actions/runs/46672443783
