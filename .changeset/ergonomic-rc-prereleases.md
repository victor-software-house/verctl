---
verctl: minor
---

Cut, advance, and graduate prerelease trains without editing `.config/ver.toml`.
Manifest prereleases continue their active tag automatically, fragments accept `<bump>-<tag>` and `graduate`, and `ver version` and `release.yml` accept `--prerelease`, `--graduate`, and `--package`.
`check versions` replays config-free transitions deterministically, and open graduation Version PRs stay open across unrelated commits.
