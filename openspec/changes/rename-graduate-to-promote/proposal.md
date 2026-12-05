# Rename `graduate` to `promote` for prerelease-to-stable transitions

Queue row: `VER-188`

## Motivation

Release engineering tools and package ecosystems more commonly say "promote a prerelease to stable" than "graduate".
Because `VER-178` has not shipped in a release yet (`0.10.0-rc.4` is next), renaming `graduate` to `promote` now establishes clear terminology with zero external migration cost.

## Changes

1. Rename `--graduate` (`VERCTL_GRADUATE`) to `--promote` (`VERCTL_PROMOTE`), `<pkg>: graduate` to `<pkg>: promote`, and `PrereleaseIntent::Graduate` / `VersionAction::Graduate` to `Promote` with no compatibility alias.
2. Rename `graduate` inputs in `.github/workflows/release.yml`, `.github/workflows/self-release.yml`, and `actions/version-pr/action.yml` to `promote`.
3. Update Version PR rendering and hidden markers to `Promoting prerelease to stable.`, `promote` / `promoting`, and `<!-- verctl:promote:... -->`.
4. Update operator templates, committed renders, tests, and `insta` snapshots.
