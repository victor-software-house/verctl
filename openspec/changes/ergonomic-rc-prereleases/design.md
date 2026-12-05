# Design: Cut and graduate RC prereleases without editing repository config

## Context

`verctl` already rolls up every candidate fragment from first-parent git history on graduation, marks candidate GitHub Releases with `prerelease: true` and `make_latest: false`, tags npm candidates under `--tag <tag>`, and verifies every Version PR offline in `check versions`.
The only friction is that `.config/ver.toml`'s `prerelease` key was overloaded to control both active continuation and graduation.

## Decisions

1. **Manifest-carried continuation when `.config/ver.toml` omits `prerelease`.**
   When a package omits `prerelease` in `.config/ver.toml` and its manifest version parses as a counted prerelease (`<base>-<tag>.<count>`, excluding `0.0.0-*`), `prepare` keeps the active `<tag>` across subsequent bumps and treats zero pending fragments as a no-op.
   A static `prerelease = "<tag>"` in `.config/ver.toml` stays supported as a permanent prerelease channel for packages that always publish candidates.
   - *Alternative considered*: Store train state in a second file such as `.changeset/pre.json` (the Changesets v2 pattern).
     That alternative lost because entering and graduating a train still requires committing and merging separate state-toggle pull requests.
   - *Override and disable path*: Set `prerelease = "<tag>"` in `.config/ver.toml` for permanent channels, or pass `--prerelease <tag>` / `--graduate` (or fragment directives) to switch or leave a manifest-carried train.

2. **Per-package fragment directives (`<bump>-<tag>` and `graduate`).**
   `PackageBump::parse` accepts optional `-<tag>` on any bump (`patch-rc`, `patch!-rc`, `minor-rc`, `major-rc`, `none-rc`) and bare `graduate` (parsed as `Bump::None` with `PrereleaseIntent::Graduate`).
   Multiple fragments naming the same package fold by taking the highest bump and highest lexicographic prerelease tag; mixing a prerelease tag and `graduate` for the same package fails the plan naming both.
   When a `graduate` or `none-<tag>` fragment has an empty body, changelog rendering skips an empty bullet and still recovers all earlier candidate fragments.
   - *Alternative considered*: Use top-level fragment keys `verctl:prerelease` and `verctl:graduate`.
     That alternative lost because a single fragment in a multi-package repository could not put one package on `rc` while releasing a sibling package stable.

3. **Explicit one-step CLI and workflow overrides (`--prerelease`, `--graduate`, `--package`).**
   `ver version` adds `--prerelease <TAG>` (`VERCTL_PRERELEASE`), `--graduate` (`VERCTL_GRADUATE`), and repeatable comma-delimited `--package <NAME>` (`VERCTL_PACKAGE`).
   `--prerelease` and `--graduate` conflict; `--package` requires one of them and validates every name against `.config/ver.toml` before any write.
   Graduating a package whose `.config/ver.toml` pins `prerelease` fails naming that static pin, and `--graduate` with no prerelease package targeted fails instead of returning an empty no-op.
   `.github/workflows/release.yml` adds `prerelease`, `graduate`, and `packages` inputs forwarded to `ver version` via environment variables.
   - *Alternative considered*: Add separate subcommands `ver prerelease enter` and `ver prerelease exit`.
     That alternative lost because `ver version` already owns all Version PR planning, dry-run previews, pins, templates, lockfiles, and PR updates.

4. **Deterministic offline replay in `check versions` (`content.rs`).**
   In `Replay::run`, for packages whose merge-base config omits `prerelease`, infer only the target prerelease mode (`Stable` or `Tag(<head_tag>)`) from the difference between the merge-base manifest and HEAD manifest.
   Pass that validated mode into `prepare::plan_with_overrides` so `major.minor.patch`, the candidate `.count`, candidate changelog rollup, pins, served files, and lockfiles are all recomputed from the merge-base tree and compared byte-for-byte.
   - *Alternative considered*: Skip `content.rs` checks on graduation Version PRs.
     That alternative lost because skipping replay would allow unverified edits or forged versions inside a Version PR.

5. **Preserve open graduation Version PRs across unrelated default-branch pushes.**
   When `open_or_update_pr` creates or updates a Version PR that graduates one or more packages with no pending fragments, it appends an HTML comment `<!-- verctl:graduate:<pkg1>,<pkg2> -->` to the PR body.
   When `close_stale_pr` runs on an empty plan, it reads the open PR body and leaves the PR open while any listed package is still at a prerelease version at `HEAD`.
   If a new fragment merges onto the default branch, the plan is non-empty and `open_or_update_pr` supersedes the PR with the next candidate.
   - *Alternative considered*: Leave `close_stale_pr` unchanged.
     That alternative lost because any unrelated documentation or queue commit merging to `main` would close an open graduation Version PR before the operator merges it.
