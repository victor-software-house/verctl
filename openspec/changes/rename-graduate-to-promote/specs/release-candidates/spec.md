## ADDED Requirements

### Requirement: Prerelease promotion uses the `promote` verb

`ver bump --promote` (`VERCTL_PROMOTE`), `<pkg>: promote` fragments, and `promote: true` on `release.yml` and `actions/version-pr` SHALL promote prerelease packages back to stable.
`ver bump --graduate` SHALL fail with exit code 2 as an unknown argument, and promotion Version PRs SHALL emit `Promoting prerelease to stable.` and `<!-- verctl:promote:... -->`.

#### Scenario: Promoting a prerelease package via CLI flag

- **WHEN** `demo` is at `0.8.2-rc.1` and `ver bump --promote --no-pr` runs
- **THEN** `demo` bumps to `0.8.2` and `ver bump --graduate` fails with exit code 2
