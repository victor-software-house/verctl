# release-asset-formats Specification

## Purpose

Define release asset packaging formats (`tar.gz`, `zip`, `raw`), custom asset names, external asset targets, HTTP `Content-Type` inference on Release uploads, and reusable workflow outputs.

## Requirements

### Requirement: Each asset target declares or defaults its packaging format

An `assets.<id>` target SHALL accept `format` with values `tar.gz`, `zip`, or `raw`, defaulting to `tar.gz` when omitted.
A target with `format: tar.gz` SHALL preserve all existing tarball defaults and validation.

#### Scenario: Omitted format defaults to tar.gz

- **WHEN** `.ctl/ver.yaml` declares `assets.linux-x64: {}` without `format`
- **THEN** `Config::load` resolves `format` to `tar.gz` and asset name `{bin}_{version}_linux_x64.tar.gz`

#### Scenario: Unknown format is rejected at load

- **WHEN** `.ctl/ver.yaml` declares `assets.linux-x64: {format: rar}`
- **THEN** `Config::load` fails naming `assets.linux-x64.format` and the allowed values `tar.gz`, `zip`, `raw`

### Requirement: Target asset names support non-tarball formats

An `assets.<id>` target SHALL accept `name` as a plain filename with `{bin}`, `{version}`, `{os}`, `{arch}`, and `{id}` placeholders.
`tarball` SHALL remain accepted for `format: tar.gz` and SHALL fail load when paired with `name` or when `format` is not `tar.gz`.
Two targets resolving to the same asset filename SHALL fail `Config::load`.

#### Scenario: Raw macOS installer name

- **WHEN** `.ctl/ver.yaml` declares `assets.macos-pkg: {format: raw, file: build/App.pkg}`
- **THEN** `verctl status --github-output` lists `App.pkg` in `declared`

#### Scenario: Custom name overrides file basename

- **WHEN** `.ctl/ver.yaml` declares `assets.macos-pkg: {format: raw, file: build/out.pkg, name: "App-{version}.pkg"}` for version `1.2.0`
- **THEN** `verctl status --github-output` lists `App-1.2.0.pkg` in `declared`

#### Scenario: tarball rejected on raw target

- **WHEN** `.ctl/ver.yaml` declares `assets.macos-pkg: {format: raw, tarball: "App.tar.gz", file: build/App.pkg}`
- **THEN** `Config::load` fails naming `assets.macos-pkg.tarball` and `name`

### Requirement: Raw targets stage one file without tar

When `format` is `raw` and `external` is `false`, `assets.<id>.file` SHALL be required inside the repository.
`verctl release asset <id>` SHALL run `prepare` and `build` and reject symlinks for both `file` and `<root>/<name>` under the canonical root.
It SHALL keep matching device/inode files in place and otherwise copy via a temporary file and `rename` without `tar`.
When every target is `raw`, `assets.generated` SHALL fail `Config::load`.

#### Scenario: Building a raw installer asset

- **WHEN** `assets.macos-pkg` sets `format: raw`, `build: [mise, run, package]`, and `file: build/App.pkg`, and `mise run package` writes `build/App.pkg`
- **THEN** `verctl release asset macos-pkg` copies `build/App.pkg` to `App.pkg` at the repository root without running `tar`

#### Scenario: Keeping a raw installer asset in place

- **WHEN** `assets.macos-pkg` sets `format: raw` and `file: App.pkg`, and `App.pkg` already sits at `<root>/App.pkg`
- **THEN** `verctl release asset macos-pkg` detects the matching device and inode before writing and keeps `App.pkg` intact without truncating it

#### Scenario: Missing raw file after build

- **WHEN** `assets.macos-pkg` sets `format: raw` and `file: build/App.pkg`, and the build does not create `build/App.pkg`
- **THEN** `verctl release asset macos-pkg` fails naming `assets.macos-pkg.file` and `build/App.pkg`

#### Scenario: Symlinked raw file is rejected

- **WHEN** `assets.macos-pkg` sets `format: raw` and `file: build/App.pkg`, and either `build/App.pkg` or `App.pkg` at the repository root is a symlink
- **THEN** `verctl release asset macos-pkg` refuses to stage it and fails naming the symlink path

#### Scenario: Generated files rejected on raw-only config

- **WHEN** every target under `assets` sets `format: raw` and `assets.generated` is non-empty
- **THEN** `Config::load` fails naming `assets.generated`

### Requirement: Zip targets pack zip archives

When `format` is `zip`, `assets.<id>` SHALL default its asset name to `{bin}_{version}_{os}_{arch}.zip`.
`verctl release asset <id>` SHALL pack the target's binary or `files` (plus `generated` files) into a `.zip` archive at `<root>/<name>` preserving Unix executable mode bits.

#### Scenario: Packing a zip target

- **WHEN** `assets.linux-x64` sets `format: zip` and builds `target/x86_64-unknown-linux-gnu/release/demo`
- **THEN** `verctl release asset linux-x64` writes `demo_1.2.0_linux_x64.zip` containing `demo` with mode `0755`

### Requirement: External targets gate release completeness without matrix jobs

An `assets.<id>` target SHALL accept `external: true` (default `false`).
`verctl status --github-output` SHALL include an external target's asset name in `declared` and SHALL omit it from `matrix`.
`verctl release asset <id>` SHALL refuse an external target and direct the caller to `verctl release --assets-dir`.

#### Scenario: Mixed external and built targets

- **WHEN** `.ctl/ver.yaml` declares `macos-pkg: {format: raw, name: App.pkg, external: true}` and `linux-x64: {}`
- **THEN** `verctl status --github-output` writes `declared=App.pkg,demo_1.2.0_linux_x64.tar.gz` and includes only `linux-x64` in `matrix`

#### Scenario: External-only assets uploaded via assets-dir

- **WHEN** `.ctl/ver.yaml` declares `macos-pkg: {format: raw, name: App.pkg, external: true}` and `build/App.pkg` exists
- **THEN** `verctl release --assets-dir build` creates the draft Release, uploads `App.pkg`, and publishes the Release atomically

#### Scenario: External target rejected by release asset

- **WHEN** a caller runs `verctl release asset macos-pkg` on a target with `external: true`
- **THEN** the command fails naming `macos-pkg` as external and mentioning `--assets-dir`

### Requirement: Asset uploads set Content-Type from filename suffix

[`verctl-github`][github] SHALL set the HTTP `Content-Type` header on each release asset upload from its filename suffix, defaulting unknown extensions and `.pkg` files to `application/octet-stream`.

#### Scenario: Uploading a pkg, zip, and tarball

- **WHEN** `verctl release --assets-dir build` uploads `App.pkg`, `app.zip`, and `app-linux-x64.tar.gz`
- **THEN** the GitHub upload requests send `application/octet-stream` for `App.pkg`, `application/zip` for `app.zip`, and `application/gzip` for `app-linux-x64.tar.gz`

### Requirement: Reusable release workflow exposes release outputs

[`.github/workflows/release.yml`][release-yml] SHALL expose `released`, `tag`, and `version` as `workflow_call` outputs so downstream jobs can trigger package-manager bumps without a separate plan script.

#### Scenario: Downstream tap job reads workflow outputs

- **WHEN** a caller workflow invokes `.github/workflows/release.yml` and a release publishes `v1.2.0`
- **THEN** `needs.release.outputs.released` is `"true"`, `needs.release.outputs.tag` is `"v1.2.0"`, and `needs.release.outputs.version` is `"1.2.0"`

[github]: ../../../crates/verctl-github/src/lib.rs
[release-yml]: ../../../.github/workflows/release.yml
