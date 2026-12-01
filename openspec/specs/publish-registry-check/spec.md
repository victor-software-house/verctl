# publish-registry-check Specification

## Purpose

How the registry decides whether a version is published, how verctl asks it, and which packages have no registry check.

## Requirements

### Requirement: The registry decides whether a version is published

For a package with a registry check, `verctl release` SHALL query the registry
before the publisher runs.
It SHALL report `already` without running the publisher when the registry has
the version.
After the publisher runs it SHALL query again with a bounded backoff,
and fail unless the registry lists the version.

A package with no registry check SHALL succeed on a zero exit or on stderr
that shows the version already exists.

#### Scenario: A rerun after the tag push failed

- **WHEN** crates.io lists `demo` `0.4.6` and tag `v0.4.6` is missing
- **THEN** `verctl release` at the version commit does not run `cargo publish`, creates `v0.4.6`, and reports `demo` as `already`

#### Scenario: A publisher that exits zero without publishing

- **WHEN** the publisher exits zero and `query` still does not print `0.4.6` when the backoff ends
- **THEN** `verctl release` exits non-zero, names `demo@0.4.6`, and creates no tag

#### Scenario: Registry metadata lags the publish

- **WHEN** the publisher exits zero, the first `query` after it does not print `0.4.6`, and a retry within the bound does
- **THEN** `verctl release` reports `demo@0.4.6` as published and goes on to the tag

### Requirement: How verctl asks the registry

A cargo package SHALL be checked by reading its crates.io sparse index file
when all of these hold:

- it uses the stock publisher
- its publish target is crates.io
- it declares no `query`

The path is built from the lowercased name.
The check SHALL look in that file for a `vers` equal to the version.
Any other package with a `query` SHALL be checked by running it in the
package's directory.

#### Scenario: A workspace member is not the registry

- **WHEN** crate `demo` is a member of the workspace at `0.4.6` and the crates.io index file for `demo` has no `0.4.6` line
- **THEN** `verctl release` runs `cargo publish`

#### Scenario: A crate name with capitals

- **WHEN** crate `Demo_Crate` is at `0.4.6` and crates.io lists `0.4.6`
- **THEN** verctl reads `https://index.crates.io/de/mo/demo_crate`, finds `0.4.6`, and reports `already`

#### Scenario: A package-level config the publisher never reads

- **WHEN** crate `demo` lives in `crates/demo`, `crates/demo/.cargo/config.toml` sets `registry.default = "internal"`, and the stock publisher runs from the repository root with `--manifest-path`
- **THEN** verctl ignores that file, as `cargo publish` does, and treats the target as crates.io

#### Scenario: A scoped npm registry

- **WHEN** `.npmrc` in a bun package's directory maps its scope to a private registry
- **THEN** the bun `query` runs in that directory and queries only the private registry

### Requirement: Packages without a registry check

A package SHALL have no registry check in any of these cases:

- it has `query: []`
- its upload command is overridden, whatever its publisher, and it declares no
  `query`
- it is a cargo package with no `query` whose target is another registry or
  unknown

#### Scenario: A manifest that publishes elsewhere

- **WHEN** crate `demo` sets no `registry` in `.ctl/ver.yaml` but its `Cargo.toml` has `publish = ["internal"]`, and it declares no `query`
- **THEN** verctl reads no crates.io index, runs `cargo publish`, and succeeds on its zero exit

#### Scenario: A runner whose Cargo home names another default

- **WHEN** crate `demo` sets no `registry`, its manifest has no `publish` list, and `$CARGO_HOME/config.toml` sets `registry.default = "internal"`
- **THEN** verctl treats the target as not crates.io, reads no crates.io index, and runs `cargo publish`

#### Scenario: An overridden cargo publisher

- **WHEN** crate `demo` replaces the stock publisher with its own argv and declares no `query`
- **THEN** verctl treats the target as unknown, reads no crates.io index, and runs the publisher

#### Scenario: An overridden bun publisher

- **WHEN** bun package `web` replaces the stock publisher with `npm publish --registry` pointed at the [example registry][example-registry] and declares no `query`
- **THEN** verctl runs no `bun pm view` query and runs the publisher

#### Scenario: A crate on another registry

- **WHEN** crate `demo` sets `registry: internal` and declares no `query`
- **THEN** verctl reads no index, runs `cargo publish`, succeeds on its zero exit, and treats an "already exists" error as `already`

[example-registry]: https://registry.example.com

### Requirement: verctl reads crate owners and trusted publishers

For each crate that publishes to crates.io, verctl SHALL read the crate's owners from `GET /api/v1/crates/{name}/owners`, which needs no token.

It SHALL read the trusted publisher entries from `GET /api/v1/trusted_publishing/github_configs?crate={name}` only with an owner's token, because crates.io serves them to owners alone.
It SHALL name each crate that is missing, lacks a listed owner, or, with that token, lacks a trusted publisher for the release workflow.

#### Scenario: A crate the registry lacks

- **WHEN** workspace member `shrub-process` is at `0.7.0` and `GET /api/v1/crates/shrub-process/owners` answers 404
- **THEN** verctl reports `shrub-process` as missing from crates.io

#### Scenario: Owners against the declared list

- **WHEN** `.ctl/ver.yaml` sets `owners: [any-victor]` and `GET /api/v1/crates/demo/owners` lists only `alice`
- **THEN** verctl reports `demo` as lacking owner `any-victor`, and names the owners it found

#### Scenario: Trusted publishers without a token

- **WHEN** no owner's token is set
- **THEN** verctl sends no request to `/api/v1/trusted_publishing/github_configs`, and reports the trusted publisher as not checked

### Requirement: `owners` names the expected owners once, with a per-package override

The top-level `owners` key of `.ctl/ver.yaml` SHALL list the crates.io logins every package must have as owners.
A package's own `owners` SHALL replace the top-level list for that package.
Omitted at both levels, a package SHALL have no owner proof.
An empty list or a login listed twice SHALL fail the load and name the field.

#### Scenario: The default list

- **WHEN** `.ctl/ver.yaml` sets `owners: [any-victor]` and declares packages `core` and `app` with no `owners` of their own
- **THEN** verctl expects `any-victor` among the owners of both crates

#### Scenario: A package override

- **WHEN** `.ctl/ver.yaml` sets `owners: [any-victor]`, and package `app` sets `owners: [any-victor, alice]`
- **THEN** verctl expects `any-victor` and `alice` among the owners of `app`, and only `any-victor` for every other package

#### Scenario: An empty list

- **WHEN** package `app` sets `owners: []`
- **THEN** loading `.ctl/ver.yaml` fails and names `packages[app].owners`

### Requirement: `release_workflow` names the workflow file that publishes

The top-level `release_workflow` key of `.ctl/ver.yaml` SHALL name the file under `.github/workflows/` whose run publishes, as crates.io reads it from the OIDC `workflow_ref` claim.
Omitted, it SHALL be `release.yml`.
A value that is not a plain file name ending in `.yml` or `.yaml` SHALL fail the load and name the field.

#### Scenario: The default file

- **WHEN** `.ctl/ver.yaml` sets no `release_workflow`
- **THEN** the `trust` check looks for a trusted publisher entry naming `release.yml`

#### Scenario: A caller of another name

- **WHEN** `.ctl/ver.yaml` sets `release_workflow: self-release.yml`
- **THEN** the `trust` check looks for an entry naming `self-release.yml`

#### Scenario: A path instead of a file name

- **WHEN** `.ctl/ver.yaml` sets `release_workflow: .github/workflows/release.yml`
- **THEN** loading `.ctl/ver.yaml` fails and names `release_workflow`
