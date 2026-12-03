# dependent-requirement-rewrites Specification

## Purpose

How `verctl version` rewrites workspace dependency requirements that a version bump leaves out of range, and how `verctl check versions` verifies them.

## Requirements

### Requirement: Out-of-range workspace requirements are rewritten and patch-bumped

When a bumped workspace package leaves an explicit dependency requirement in another declared `Cargo.toml` or `package.json` out of range, `verctl version` SHALL rewrite it keeping its operator and precision.
If that dependent is not already bumped and is not at `0.0.0`, `verctl version` SHALL bump it by a patch and append an `Updated dependencies:` entry in its CHANGELOG section.

#### Scenario: Cargo workspace minor bump leaves dependent range behind

- **WHEN** `app` depends on workspace crate `core` with `version = "0.3"`, `core` is at `0.3.2` with a `minor` fragment, and `verctl version` runs
- **THEN** `core` moves to `0.4.0`, `app`'s requirement rewrites to `"0.4"`, `app` bumps by a patch, and `app`'s CHANGELOG section lists `- core@0.4.0` under `- Updated dependencies:`

### Requirement: Dynamic protocols and in-range requirements stay untouched

Dynamic workspace and catalog specifiers (`workspace:*`, `workspace:^`, `workspace:~`, `catalog:`, path-only, and `{ workspace = true }`) and requirements that still admit the new version SHALL stay untouched.

#### Scenario: Explicit npm workspace range rewrites while workspace star stays untouched

- **WHEN** `app/package.json` declares `"core": "workspace:^1.2.0"` and `"util": "workspace:*"`, both `core` and `util` bump to `2.0.0`, and `verctl version` runs
- **THEN** `"core"` rewrites to `"workspace:^2.0.0"`, `"util"` stays `"workspace:*"`, `app` bumps by a patch, and `app`'s CHANGELOG section lists only `core@2.0.0`

### Requirement: Version content check accepts rewritten requirements

`verctl check versions` SHALL accept every dependent requirement rewrite that `verctl version` produces on a Version PR and SHALL refuse any requirement change neither the version step nor a pin explains.

#### Scenario: Version PR with rewritten requirement passes and tampered edit fails

- **WHEN** a Version PR applies `verctl version` on a workspace whose dependent range moves from `"0.3"` to `"0.4"`
- **THEN** `verctl check versions` passes, and editing that requirement to `"0.9"` makes `verctl check versions` fail naming `crates/app/Cargo.toml`
