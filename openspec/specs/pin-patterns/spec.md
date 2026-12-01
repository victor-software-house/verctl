# pin-patterns Specification

## Purpose

How a pin pattern marks where a version starts and ends, so a version step never rewrites part of a longer version.

## Requirements

### Requirement: A pattern bounds the version on both sides

Loading `.ctl/ver.yaml` SHALL fail on a pattern whose `match` has no boundary on either side of `{version}`.
A side's literal is the text between `{version}` and the pattern's edge, on that side.
A side SHALL be bounded when its literal contains at least one character that is not an ASCII digit, `.`, `-`, or `+`.

The message SHALL name the pattern id and the side, and SHALL show what to change in `match` on that side.

#### Scenario: A match that ends at the placeholder

- **WHEN** `.ctl/ver.yaml` declares `patterns.skill.match: "version: {version}"` without `whole_line`, and `verctl check` runs
- **THEN** it exits non-zero
- **AND** the message names `skill` and `whole_line: true`

#### Scenario: A match that ends in a dot

- **WHEN** `.ctl/ver.yaml` declares `patterns.mention.match: "verctl@{version}."`, and `verctl check` runs
- **THEN** it exits non-zero and names `mention`

#### Scenario: A lone dash after the placeholder

- **WHEN** `.ctl/ver.yaml` declares `patterns.asset.match: "v{version}-"`, and `verctl check` runs
- **THEN** it exits non-zero and names `asset` and the `-`

#### Scenario: A file name on both sides

- **WHEN** `.ctl/ver.yaml` declares `patterns.tarball.match: "name-{version}.tar.gz"`, and `verctl check` runs
- **THEN** the pattern loads

#### Scenario: A file name after the version

- **WHEN** `patterns.asset.match` is `download/v{version}-linux` and the pinned file contains `download/v1.2.3-linux-x64.tar.gz`
- **THEN** the pattern loads and `version` rewrites `1.2.3`

### Requirement: A digit next to the placeholder leaves a side open

A side SHALL be open when its character next to `{version}` is an ASCII digit, or a `.` followed outward by an ASCII digit.
The rest of its literal does not change that.

#### Scenario: A digit next to the placeholder

- **WHEN** `.ctl/ver.yaml` declares `patterns.asset.match: "v{version}.5x"`, and `verctl check` runs
- **THEN** it exits non-zero and names `asset` and `.5x`

#### Scenario: A digit before the placeholder

- **WHEN** `.ctl/ver.yaml` declares `patterns.asset.match: "x1{version}-linux"`, and `verctl check` runs
- **THEN** it exits non-zero and names `asset` and `x1`

### Requirement: A line bounds a line-owning pattern

With `whole_line: true`, the line start or end SHALL bound a side, unless the literal on that side is made only of digits, `.`, `-`, and `+`.

#### Scenario: A line-owning pattern with a dash after the version

- **WHEN** `.ctl/ver.yaml` declares `patterns.skill.match: "version: {version}-"` with `whole_line: true`, and `verctl check` runs
- **THEN** it exits non-zero and names `skill`

#### Scenario: A line-owning pattern

- **WHEN** `.ctl/ver.yaml` declares `patterns.skill.match: "version: {version}"` with `whole_line: true`, and `verctl check` runs
- **THEN** the pattern loads

### Requirement: A pin reads and writes a prerelease version

A bounded pattern's `{version}` SHALL match a version verctl writes: a stable version, or a candidate `<tag>.<count>`.
`verctl version` SHALL rewrite that whole version to the new one.

#### Scenario: From a candidate to the next

- **WHEN** `skills/demo/SKILL.md` contains `version: 0.8.0-rc.1`, its pattern is `version: {version}` with `whole_line: true`, and `verctl version` moves `demo` to `0.8.0-rc.2`
- **THEN** `skills/demo/SKILL.md` contains `version: 0.8.0-rc.2`

#### Scenario: From a candidate to stable

- **WHEN** `README.md` contains `verctl@0.8.0-rc.2 in CI`, its pattern is `verctl@{version} in CI`, and `verctl version` moves `verctl` to `0.8.0`
- **THEN** `README.md` contains `verctl@0.8.0 in CI`

### Requirement: A tool pin moves a prerelease include

A `tool` pin SHALL move each include of the tool's own repository whose `?ref=v` value is a version verctl writes, a candidate included.
A `?ref=v` value that starts with a digit and is not a whole version SHALL fail the pin and leave its file unchanged.

When a `?ref=v` value does not start with a digit, it SHALL stay unchanged and SHALL NOT fail the pin.

#### Scenario: A candidate ref

- **WHEN** `mise.toml` pins `github:victor-software-house/verctl` and includes `verctl.git//tasks/ver?ref=v0.8.0-rc.1`, and `verctl version` moves `verctl` to `0.8.0`
- **THEN** `mise.toml` includes `verctl.git//tasks/ver?ref=v0.8.0`

#### Scenario: A ref that is not a version

- **WHEN** `mise.toml` includes `verctl.git//tasks/ver?ref=v1.2.3_local`, and `verctl version` bumps `verctl`
- **THEN** it exits non-zero, naming `mise.toml` and `v1.2.3_local`
- **AND** `mise.toml` is unchanged
