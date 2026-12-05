## ADDED Requirements

### Requirement: Structured Version PR bodies render declaratively from `version-pr.jinja`

`verctl version --pr` SHALL render Version PR bodies from `version-pr.jinja` (or `proposal.template`) with a bump summary table, prerelease/graduation banner, lifted breaking changes and highlights, graduation rollup counts, and per-package changelog previews (collapsible `<details>` for multiple packages).
It SHALL rewrite `closes`/`fixes`/`resolves #N` to `refs #N` inside previews and truncate in stages within GitHub's 65,536-character limit.

#### Scenario: Multi-package Version PR uses summary table and collapsible details

- **WHEN** a Version PR bumps `core` from `0.8.0` to `0.9.0` with a breaking entry and `cli` from `0.4.0` to `0.4.1`
- **THEN** the rendered Version PR body includes the package bump summary table, lifts the breaking entry above the fold, and wraps each package changelog inside a `<details>` block

#### Scenario: Closing keywords are neutralized in Version PR previews

- **WHEN** a fragment body contains `Fixes #42 and closes #99`
- **THEN** the Version PR body rewrites them to `refs #42 and refs #99` while leaving `CHANGELOG.md` unchanged
