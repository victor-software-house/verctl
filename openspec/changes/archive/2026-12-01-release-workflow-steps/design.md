# Design

## 1. Callers scope tools with profiles

The `mise-ignored-config-paths` input goes, and callers declare tools that only their own tasks need in a profile `mise-env` leaves out (operator, 2026-11-29).
Every job then loads the same configs, so every job shares one mise cache key with the action's default prefix.

Alternative: keep the input, with its path check moved into a 12-term `if:` expression and into `verctl status`.
It lost because a profile already scopes tools, and only that expression could run the check before mise in one command.

The override is `mise-env` itself: a caller names the profiles every job loads.

## 2. The release profile puts the build on PATH

The download path `RUNNER_TEMP/verctl-build` is a contract between `release.yml` and the caller's mise config.
`mise.release.toml` sets `_.path` to it, and its `ver` task runs the binary by full path.
In a test, `mise run` resolved a bare `verctl` to another one on PATH, while `mise exec` found the build.

The template reads `RUNNER_TEMP` with an empty default.
`mise lock` reads the profile on a developer's machine, where the variable is unset, and a plain `env.RUNNER_TEMP` stops mise there.

Alternatives:

- `[settings] activate_aggressive = true` lost because it changes the PATH of every task in the run, such as the `cargo` an asset build uses.
- Tar with `archive: false` keeps the mode bits but moves the same command into an extract step and adds a pack step.
- A second one-line step that appends to `GITHUB_PATH` complies, but moves no logic.

The disable path is to pass no `verctl-artifact`: no step downloads a build, and `VERCTL_TOOL` names the plan's verctl.

## 3. mise exec selects the plan's verctl

`VERCTL_TOOL` is `packslip:victor-software-house/verctl@<version>` when plan reports a version and `verctl-artifact` is empty, and empty otherwise.
The install step runs `mise install --locked "${VERCTL_TOOL}"`, so the run's lock still decides the install.
The verctl steps run `mise exec ${VERCTL_TOOL:+"${VERCTL_TOOL}"} -- verctl`.
`mise exec` fails when verctl is missing, so the `test -x` and `--version` lines go.

Alternative: keep `VERCTL_BIN` from `mise which`.
It lost because the path was needed only while jobs ran from a second checkout, which every job dropped when it began checking out the run's commit.

## 4. verctl owns the registry-token check

`verctl release --new` fails without `VERCTL_REGISTRY_TOKEN` before it loads the config, and names the `registry-token` secret.
Every verctl from 0.8.6-rc.4 has the check.
The workflow keeps only the order the shell step gave.
Under `publish-new`, the mint step's `if:` skips when `REGISTRY_TOKEN_SET` is false.
Then no trusted-publishing token is minted for a run that fails.

Alternative: keep the shell step. It lost because it repeats a check that verctl already runs and tests.

## 5. The minimum check in verctl

Plan runs `mise run ver status --min-version "${MINIMUM}" --github-output "$GITHUB_OUTPUT"`, with `MINIMUM: 0.8.6-rc.14` in its `env`.
0.8.6-rc.14 is the first release with `--min-version`, and the first whose served `ver` task installs `packslip:victor-software-house/verctl`.
`status --github-output` writes `verctl-version`, which the job exposes for the later jobs.
A verctl that predates the option fails on clap's unexpected-argument error, not on the minimum message (operator, 2026-11-29).

A step after Plan runs `mise install --locked "${VERCTL_TOOL}"`, with `VERCTL_TOOL` set to `packslip:victor-software-house/verctl@<verctl-version>`.
It keeps the check that the caller's lock lists that entry, and fails before any asset job.
Plan only reads, so the check after it still fails the run before anything is built or published.

Alternative: keep the `sort -V` shell step.
It lost because the policy allows one command per step, and verctl already compares versions in semver order.

The override is the workflow ref: the minimum moves only with it.
The disable path for the install step is `verctl-artifact`, under which every job runs the run's own build, which Plan checks too.
