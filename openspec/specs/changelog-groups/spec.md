# changelog-groups Specification

## Purpose

How a fragment names its changelog group and how entries render under one heading per group.

## Requirements

### Requirement: A fragment may name a changelog group

verctl SHALL read an optional `verctl:group` key from fragment frontmatter,
accept `added`, `changed`, and `fixed`, and fail on any other value.
The key SHALL NOT count as a package.

#### Scenario: Grouped fragment

- **WHEN** a fragment sets `demo: patch` and `verctl:group: fixed`
- **THEN** it bumps only `demo` and its entry belongs to the Fixed group

#### Scenario: Unknown group

- **WHEN** a fragment sets `verctl:group: security`
- **THEN** the parse fails with `unknown verctl:group "security"`

### Requirement: Grouped sections render under headings

A changelog section where no fragment names a group SHALL render as a flat
list, byte for byte as before.
A section where any fragment names a group SHALL render `### Added`,
`### Changed`, and `### Fixed` headings in that order, omitting empty ones,
and SHALL put an ungrouped fragment under `### Changed`.

#### Scenario: No group

- **WHEN** a section's fragments name no group
- **THEN** the section is `## demo 1.0.1` followed by one bullet per fragment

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
