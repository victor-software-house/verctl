# release-only Specification

## Purpose

How a package is released on GitHub only, with no registry upload.

## Requirements

### Requirement: A package may be released on GitHub only

A package with `publisher: none` SHALL be published with no upload command.
`release` SHALL still create its tag and GitHub Release.

#### Scenario: Private binary

- **WHEN** `.ctl/ver.yaml` declares `demo` at `Cargo.toml` with `publisher: none`, and the manifest sets `publish = false`
- **THEN** `verctl release --dry-run` lists `demo` via `release only` and would create `v0.0.1`

#### Scenario: Rerun after the Release exists

- **WHEN** `release` runs again for a release-only package whose Release already exists
- **THEN** it reports that Release and creates nothing

### Requirement: A release-only package names no registry

The load SHALL fail when a package sets `publisher: none` together with `registry` or `publish`.

#### Scenario: Registry beside none

- **WHEN** a package sets `publisher: none` and `registry: crates-io`
- **THEN** loading `.ctl/ver.yaml` fails with a message that names the package and says it has `publisher: none`

### Requirement: Only none uploads nothing

The load SHALL fail when `publishers` declares a `none` entry.
Resolving any other publisher to an empty upload command SHALL fail and name the package.

#### Scenario: Empty publish command

- **WHEN** a package sets `publish: []`
- **THEN** resolving its publisher fails with a message that says it renders an empty command and points at `publisher: none`

#### Scenario: A publishers.none entry

- **WHEN** `.ctl/ver.yaml` declares `publishers.none`
- **THEN** loading it fails and says the name is reserved

### Requirement: A manifest that opts out releases on GitHub only

A package whose publisher is inferred from its manifest file name SHALL release as `publisher: none` does when its manifest opts out of publishing.
A `Cargo.toml` opts out with `package.publish` set to `false` or `[]`, read through `publish.workspace = true` from the workspace root.
For npm, `package.json` opts out with `"private": true`.
A virtual workspace manifest SHALL NOT count: its members decide one by one.

#### Scenario: A private binary with nothing written

- **WHEN** `.ctl/ver.yaml` declares `demo` at `Cargo.toml` with no `publisher`, and the manifest sets `publish = false`
- **THEN** `verctl release --dry-run` lists `demo` via `release only` and would create `v0.0.1`

#### Scenario: The setting is inherited from the workspace

- **WHEN** `crates/demo/Cargo.toml` sets `publish.workspace = true` and the root `Cargo.toml` sets `workspace.package.publish = false`
- **THEN** `verctl release --dry-run` lists `demo` via `release only`

#### Scenario: A private npm package

- **WHEN** package `web` at `package.json` declares no `publisher` and the manifest sets `"private": true`
- **THEN** `verctl release --dry-run` lists `web` via `release only`

### Requirement: A written publisher wins over the manifest

A package that names its `publisher`, declares a `publish` list, or uses a publisher whose `publishers` entry contains an `argv` SHALL be published as written, whatever its manifest shows.

#### Scenario: A named publisher wins

- **WHEN** crate `demo` declares `publisher: cargo` and its manifest sets `publish = false`
- **THEN** `verctl release --dry-run` lists `demo` via `cargo`

### Requirement: A manifest that opts out takes no publish settings

A package whose manifest opts out and that also sets `registry` or a `publish` mapping SHALL fail the plan.
The error SHALL name the package, the manifest key, and the settings to remove.

#### Scenario: Options beside a manifest that opts out

- **WHEN** crate `demo` declares `publish: {verify: false}` and its manifest sets `publish = false`
- **THEN** `verctl status` exits non-zero and its error names `demo`, `publish = false`, and the `publish` setting to remove
