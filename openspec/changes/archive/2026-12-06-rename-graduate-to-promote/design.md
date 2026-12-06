# Design: Rename `graduate` to `promote`

## Context

Prerelease promotion without editing `.config/ver.toml` landed on `main` in `VER-178` (`0.10.0-rc.4` unreleased).
Switching the verb from `graduate` to `promote` before cutting `0.10.0-rc.4` aligns the CLI, fragments, workflows, actions, and Version PR bodies on one standard release-engineering term.

## Decisions

1. **Rename every public and internal surface atomically with zero compatibility alias.**
   Remove `--graduate`, `VERCTL_GRADUATE`, `<pkg>: graduate`, and `<!-- verctl:graduate:... -->` cleanly in favor of `--promote`, `VERCTL_PROMOTE`, `<pkg>: promote`, and `<!-- verctl:promote:... -->`.
   - *Alternative considered*: Keep `--graduate` as a hidden alias.
     That alternative lost because no release has ever shipped `--graduate`, so no external caller depends on it.
