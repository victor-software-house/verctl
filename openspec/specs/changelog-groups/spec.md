# changelog-groups Specification

## Purpose

How a fragment names its changelog group and how entries render under one heading per group.

## Requirements

### Requirement: A fragment may name a changelog group

verctl SHALL read optional `verctl:group` or `_:` metadata (`kind`, `scope`, `highlight`, `prerelease_only`, `supersedes`, `stable_summary`, `migration`) from fragment frontmatter.
It SHALL accept `added`, `changed`, `performance`, `fixed`, `deprecated`, `removed`, `security`, and `breaking` (plus `feat`, `perf`, `fix`, `deprecate`, `remove`), reject unknown values or setting both `verctl:group` and `_.kind`, and never treat either key as a package.

#### Scenario: Grouped fragment

- **WHEN** a fragment sets `demo: patch` and `verctl:group: fixed`
- **THEN** it bumps only `demo` and its entry belongs to the Fixed group

#### Scenario: Unknown group

- **WHEN** a fragment sets `verctl:group: misc`
- **THEN** the parse fails with `unknown verctl:group "misc"`

#### Scenario: Structured Changesets v3 metadata block

- **WHEN** a fragment sets `demo: minor` and `_: { kind: feat, scope: core, highlight: true }`
- **THEN** it parses with group `Added`, scope `core`, and `highlight = true` without treating `_` as a package

### Requirement: Grouped sections render under headings

A changelog section where no fragment names a group or breaking mark SHALL render as a flat list.
A section where any fragment names a group or breaking mark SHALL render non-empty headings in order: `### Added`, `### Changed`, `### Performance`, `### Fixed`, `### Deprecated`, `### Removed`, `### Security`, and `### Breaking`, placing ungrouped entries under `### Changed`.

#### Scenario: No group

- **WHEN** a section's fragments name no group
- **THEN** the section renders its heading followed by one bullet per fragment with no subheading

#### Scenario: Ungrouped fragment among grouped ones

- **WHEN** a section has a `fixed` fragment, an `added` fragment, and one with no group
- **THEN** the section lists the added entry under `### Added`, the ungrouped entry under `### Changed`, and the fixed entry under `### Fixed`

### Requirement: A `patch!` entry renders under Breaking

In the section of a package that a fragment bumps by `patch!`, the fragment's entry SHALL render under a `### Breaking` heading, first, whatever its `verctl:group`.
The other entries of that section SHALL render under their groups.
In the section of another package the same fragment bumps, its entry SHALL render as an entry without the mark.

#### Scenario: A breaking patch beside a fix

- **WHEN** the `demo 0.8.1` section has a `demo: patch!` fragment and a `demo: patch` fragment with no group
- **THEN** the section lists the first entry under `### Breaking` and the second under `### Changed`, in that order

#### Scenario: The other package of the fragment

- **WHEN** a fragment sets `demo-core: patch!` and `demo-cli: patch`, and no other fragment names a group
- **THEN** the `demo-core` section lists the entry under `### Breaking`
- **AND** the `demo-cli` section is a flat list
