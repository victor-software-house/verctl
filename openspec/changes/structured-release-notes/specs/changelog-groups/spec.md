## MODIFIED Requirements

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
