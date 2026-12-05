# Design: Rename `ver version` to `ver bump`

## Context

In `0.10.0-rc.3`, the binary was renamed from `verctl` to `ver`.
`ver version` reads as a version-printing query rather than the command that applies fragment bumps and opens the Version PR.

## Decisions

1. **Rename `Command::Version(VersionArgs)` to `Command::Bump(BumpArgs)` with zero compatibility alias.**
   Keep every flag (`-d`/`--dir`, `-c`/`--config`, `-n`/`--dry-run`/`--preview`, `-p`/`--pr`, `-P`/`--no-pr`, `--prerelease`, `--graduate`, `--package`), every `VERCTL_*` environment variable, and the JSON report schema unchanged.
   - *Alternative considered*: Keep `version` as a hidden clap alias during `0.10.0`.
     That alternative lost because `verctl` is pre-1.0 (`0.10.0-rc.x`) and has always removed renamed verbs cleanly (`prepare`, `pin`, `publish`, `assets`) so operator docs and callers converge on one verb.

2. **Update every first-party caller, policy test, and operator surface in the same pull request.**
   Update `actions/version-pr/action.yml`, `.github/workflows/release.yml`, `.github/workflow-policy/verctl_policy.rego`, `crates/release/src/checks/content.rs`, help snapshots, and operator templates together so CI and consumers move atomically.
