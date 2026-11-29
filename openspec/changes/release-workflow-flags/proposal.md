# verctl flags for a one-command release workflow

## Motivation

The `workflow_scripts` policy of the organization's actions repository allows one command per job step.
verctl's reusable `release.yml` has ten blocks over that limit.
Three of them check something verctl can check itself:

1. The plan job compares the pinned verctl against a minimum with `sort -V` and writes its version to a step output.
2. The plan job checks each `mise-ignored-config-paths` entry in a shell loop before it exports the value.
3. Each `assets` job of verctl's own release reads the runner's host triple from `rustc -vV`, and assumes the build job compiled for it.

Queue row: [VER-153][ver-153].

## Changes

1. A global `--min-version <VERSION>` fails any command before it runs when the running verctl is older, in semver order.
2. `status --github-output` also writes `verctl-version`.
3. `status --mise-ignored-config-paths <PATHS>` (`VERCTL_MISE_IGNORED_CONFIG_PATHS`) checks the value and writes it as the `mise-ignored-config-paths` output.
4. `release asset --prebuilt-self` (`VERCTL_PREBUILT_SELF`) packs the running verctl for a target of the triple it was compiled for, which `build.rs` exports.
   `--prebuilt`, `--prebuilt-triple`, `VERCTL_PREBUILT` and `VERCTL_PREBUILT_TRIPLE` are removed.
5. The `assets` job of `release.yml` sets `VERCTL_PREBUILT_SELF`, and the step that named the triple goes.

The workflow steps that use items 1 to 3 change in a later pull request, after a release carries these flags.

## Capabilities

### New Capabilities

- `release-workflow-flags`: the verctl options the reusable release workflow runs one command each.

### Modified Capabilities

None in `openspec/specs/`.
The `release-asset-prebuilt` requirement of the open change `release-build-once` that names `--prebuilt` is superseded by `--prebuilt-self`.

## Impact

1. Code: `build.rs`, `src/cli.rs`, `src/main.rs`, `src/assets.rs`.
2. Workflow: the `assets` job of `release.yml`.
3. Docs: the operator instructions and skill with their templates, the README, and `AGENTS.md`.
4. Release: a patch, so the next release is a `0.8.6` candidate.
   The fragment marks it `patch!`, because the library API loses `AssetArgs.prebuilt` and `AssetArgs.prebuilt_triple` and `Cli` gains a field, which `verctl semver` would refuse in a plain patch.
   Only `release.yml` used the removed flags.
   A caller on a verctl from rc.14 up to this release that passes `--min-version` sees clap's unknown-argument error.

[ver-153]: ../../../tasks.yaml
