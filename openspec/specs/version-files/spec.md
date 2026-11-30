# version-files Specification

## Purpose

Which files hold a package's version, which stock driver reads and writes each, and the checks each driver makes.

## Requirements

### Requirement: A package's file name picks the stock driver

verctl SHALL pick a stock driver from the file name a package's `path` names, with no `driver` key: `Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, and `VERSION`.
A `driver` key or inline driver fields SHALL still override the stock driver.

#### Scenario: A Python package needs no driver

- **WHEN** `.ctl/ver.yaml` declares `{name: demo, path: pyproject.toml, publisher: none}` and `pyproject.toml` contains `[project]` with `version = "0.3.1"`
- **AND** `.changeset/fix.md` contains `demo: patch`
- **THEN** `verctl prepare --dry-run` plans `demo` from `0.3.1` to `0.3.2`

#### Scenario: A declared driver still wins

- **WHEN** the package for `pyproject.toml` declares `driver: custom`, a `drivers` entry with `read` and `write` commands
- **THEN** verctl reads and writes the version through those commands

### Requirement: pyproject.toml contains the version in project.version

The stock `pyproject.toml` driver SHALL read and write `project.version`, and SHALL keep every other byte of the file.
When `project.dynamic` lists `version`, every command that reads the version SHALL fail with an error.
The error SHALL name the package, the build backend as the version's source, and a `VERSION` file or a driver as the fix.

#### Scenario: A Python package bumps

- **WHEN** `pyproject.toml` contains `version = "0.3.1"` under `[project]` and `.changeset/fix.md` contains `demo: patch`
- **THEN** `verctl prepare` writes `version = "0.3.2"` and leaves the rest of `pyproject.toml` byte for byte

#### Scenario: A dynamic version fails

- **WHEN** `pyproject.toml` contains `dynamic = ["version"]` under `[project]`, and `.changeset/fix.md` contains `demo: patch`
- **THEN** `verctl check` exits non-zero and its error names `demo`, `project.dynamic`, and `VERSION`

### Requirement: The bump names the uv.lock refresh

When a `uv.lock` sits beside a `pyproject.toml` package or above it in the repository, `prepare` SHALL name `uv lock` as the bump's follow-up.
`prepare` names `cargo update --workspace` for `Cargo.lock` the same way, because the lockfile records the project's own version.

#### Scenario: A uv project bumps

- **WHEN** the repository root contains `uv.lock` beside `pyproject.toml`, and `.changeset/fix.md` contains `demo: patch`
- **THEN** `verctl prepare` lists `uv lock` under its next steps

### Requirement: go.mod contains the version in a comment on the module line

The stock `go.mod` driver SHALL read and write the version as a `// vX.Y.Z` comment at the end of the `module` line.
The driver SHALL keep the rest of the file.
A `module` line with no such comment SHALL read as `0.0.0`.

verctl SHALL refuse to write that comment in one case.
That case is a comment block directly above the `module` line, ending with the first paragraph that starts with `Deprecated:`.
Go then reads both as one deprecation notice.

#### Scenario: A Go module bumps

- **WHEN** `go.mod` contains `module example.com/demo // v0.4.0` and `.changeset/fix.md` contains `demo: patch`
- **THEN** `verctl prepare` writes `module example.com/demo // v0.4.1`

#### Scenario: A module with no version comment starts at 0.0.0

- **WHEN** `go.mod` contains `module example.com/demo` and `.changeset/first.md` contains `demo: patch`
- **THEN** `verctl prepare` writes `module example.com/demo // v0.0.1`

#### Scenario: A deprecation notice directly above the module line

- **WHEN** `go.mod` contains `// Deprecated: use example.com/next.` directly above `module example.com/demo`, and `.changeset/fix.md` contains `demo: patch`
- **THEN** `verctl prepare --dry-run` exits non-zero and its error names `Deprecated:`

### Requirement: A Go module's major version matches the module path

From major version 2, the Go toolchain reads a module only when its path ends in `/v<major>`.
verctl SHALL refuse a bump whose new major version is 2 or more and differs from the `/vN` suffix of the module path.
The refusal SHALL name the module path the release needs.

#### Scenario: A major bump to v2 without the path change

- **WHEN** `go.mod` contains `module example.com/demo // v1.4.0` and `.changeset/break.md` contains `demo: major`
- **THEN** `verctl prepare --dry-run` exits non-zero and its error names `example.com/demo/v2`

#### Scenario: A v2 module bumps inside major 2

- **WHEN** `go.mod` contains `module example.com/demo/v2 // v2.1.0` and `.changeset/fix.md` contains `demo: patch`
- **THEN** `verctl prepare --dry-run` plans `demo` from `2.1.0` to `2.1.1`

### Requirement: A VERSION file contains only the version

The stock `VERSION` driver SHALL read a file that contains one version and an optional final newline.
The driver SHALL write the new version followed by one newline.
A `VERSION` file containing anything else SHALL fail the load with the file's path.
A missing `VERSION` file SHALL read as `0.0.0`, `check` SHALL not create it, and `prepare` SHALL create it with the new version.

#### Scenario: A VERSION file bumps

- **WHEN** `VERSION` contains `0.0.75` and a newline, and `.changeset/fix.md` contains `templates: patch`
- **THEN** `verctl prepare` writes `0.0.76` and a newline to `VERSION`

#### Scenario: A missing VERSION file starts at 0.0.0

- **WHEN** package `setup` has `path: actions/setup/VERSION`, the file does not exist, and `.changeset/first.md` contains `setup: patch`
- **THEN** `verctl check` exits zero and leaves the file missing
- **AND** `verctl prepare` creates `actions/setup/VERSION` containing `0.0.1` and a newline

#### Scenario: A VERSION file with extra text fails

- **WHEN** `VERSION` contains `version 1.2.3`
- **THEN** `verctl check` exits non-zero and its error names `VERSION`

### Requirement: A marker line contains the version of a single-file package

A package that declares `marker: true` SHALL keep its version on one line of its file.
That line SHALL consist of a comment opener (`#`, `//`, or `<!--`), then `version:`, a space, and the version, with an optional `-->` after it.
verctl SHALL rewrite only the version on that line, and SHALL fail the load when the file contains no such line or more than one.

#### Scenario: A reusable workflow bumps

- **WHEN** package `ci` has `path: .github/workflows/ci.yml` and `marker: true`, the file contains the line `# version: 1.2.0`, and `.changeset/fix.md` contains `ci: patch`
- **THEN** `verctl prepare` rewrites that line to `# version: 1.2.1` and changes no other line

#### Scenario: A file with two marker lines fails

- **WHEN** a `marker: true` package's file contains `# version: 1.2.0` on two lines
- **THEN** `verctl check` exits non-zero and its error shows the file and both line numbers
