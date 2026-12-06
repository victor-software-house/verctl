# Cut and graduate RC prereleases without editing repository config

Queue row: `VER-178`

## Motivation

Starting, advancing, or graduating a prerelease train currently requires editing `prerelease` in `.config/ver.toml`.

1. Entering a prerelease train forces an edit to `.config/ver.toml` alongside or before the first breaking pull request.
2. Leaving `.config/ver.toml` without `prerelease` while a manifest is on `0.10.0-rc.1` immediately graduates on the next `ver version` run, so repositories must keep `prerelease = "rc"` committed for the entire train.
3. Graduating `0.10.0-rc.3` to `0.10.0` takes two separate pull requests and CI cycles: a toggle pull request deleting `prerelease = "rc"` from `.config/ver.toml`, followed by the Version PR that `release.yml` opens after that toggle merges.

## Changes

1. Make prerelease trains manifest-carried by default: when `.config/ver.toml` omits `prerelease` and a manifest contains a counted prerelease (`<base>-<tag>.<count>`), `ver version` stays on `<tag>` (no-op with zero pending fragments, advancing `<count>` on pending fragments).
2. Add per-package fragment prerelease suffixes (`<bump>-<tag>`, such as `minor-rc`, `patch!-rc`, `none-rc`) and `graduate` in `.changeset/*.md` frontmatter so a pull request can enter, switch, or graduate a prerelease train without editing `.config/ver.toml`.
3. Add `--prerelease <TAG>` (`VERCTL_PRERELEASE`), `--graduate` (`VERCTL_GRADUATE`), and `--package <NAME>` (`VERCTL_PACKAGE`) to `ver version`, plus matching `workflow_call` inputs (`prerelease`, `graduate`, `packages`) in `.github/workflows/release.yml`, so operators can cut or graduate a Version PR in one step.
4. Keep `ver check versions` deterministic by inferring only the target prerelease tag mode from HEAD manifests and replaying every numeric version, changelog rollup, pin, served template, and lockfile byte-for-byte from the merge-base.
5. Protect an open graduation Version PR from being closed by `close_stale_pr` when an unrelated fragment-free commit merges to the default branch, while still superseding it when a new fragment lands.
