# One command per step in the release workflow

## Motivation

The `workflow_scripts` policy of the organization's actions repository allows one command per job step.
verctl's reusable `release.yml` has ten blocks over that limit.
This change removes the blocks that need no new verctl release:

1. The plan job's `Ignore mise config paths` step checks the `mise-ignored-config-paths` input in a shell script of 12 command lines, and two other jobs repeat its export.
2. Four jobs put this run's verctl build first on PATH in two commands.
3. The `assets` and `publish` jobs install the plan's verctl in five commands, to export a `VERCTL_BIN` path that no job needs since every job checks out the run's commit.
4. The `publish` job checks the `registry-token` secret in a shell step, which `verctl release --new` already does.
5. The plan job checks for `release sign`, which every verctl from the 0.8.6-rc.14 minimum has.

Queue row: [VER-154][ver-154].

## Changes

1. **BREAKING for one caller:** the `mise-ignored-config-paths` input leaves `release.yml`, with every step and output that served it and the `mise-v1-trimmed` cache prefix.
   A caller keeps tools that only its own tasks need in a mise profile that `mise-env` leaves out (operator, 2026-11-29).
2. `mise.release.toml` puts `RUNNER_TEMP/verctl-build` first on PATH, and its `ver` task runs the verctl there by full path.
   The workflow step only makes the build executable.
3. The `assets` and `publish` jobs set `VERCTL_TOOL` in their job `env`, install it with `mise install --locked`, and run `mise exec ${VERCTL_TOOL:+"${VERCTL_TOOL}"} -- verctl`.
4. The registry-token check goes.
   The trusted-publishing mint step skips under `publish-new` without the secret, so no token is minted, and `verctl release --new` fails naming the secret.
5. The `release sign --help` step goes.

## Capabilities

### New Capabilities

- `release-workflow-steps`: the caller contract of the reusable workflow's mise profiles, verctl build and registry token.

### Modified Capabilities

None in `openspec/specs/`.
This change supersedes design 1.4 of the open change `reusable-release-workflow` and its requirement that a caller can keep repository-only mise configs out of the release jobs.
It also supersedes the `packslip-release` scenario in which plan fails at `Require release sign for the packslip key`.

## Impact

1. Workflow: `.github/workflows/release.yml`, and the comment in `self-release.yml`.
2. Config: `mise.release.toml`.
3. Docs: the operator instructions with their template, and the README.
4. Callers: the only external caller that passes `mise-ignored-config-paths` pins the workflow at v0.7.2.
   It moves its root Python stack into a profile when it moves the workflow ref.
5. Release: a patch fragment marked `patch!` for the removed input.

[ver-154]: ../../../tasks.yaml
