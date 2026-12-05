---
verctl: minor
---

Rename the `ver version` subcommand to `ver bump` with no backwards-compatibility alias across the CLI, `actions/version-pr`, `.github/workflows/release.yml`, and operator documentation.
`ver version` now exits 2 as an unrecognized subcommand, matching `prepare`, `pin`, `publish`, and `assets`.
Callers updating their reusable `release.yml` reference must raise their `verctl` pin to `0.10.0-rc.4` or later (`release.yml` enforces `--min-version 0.10.0-rc.4` for external callers).
