# release-notes Specification

## Purpose

Define declarative Askama and MiniJinja rendering for generated `CHANGELOG.md` sections, Version PR bodies, GitHub Release notes, and `$GITHUB_STEP_SUMMARY` reports, including ISO release dates, compare links, editorial headers, and prerelease graduation filters.

## Requirements

### Requirement: All generated Markdown surfaces render declaratively from typed templates

`verctl` SHALL render built-in `CHANGELOG.md` sections, Version PR bodies, GitHub Release bodies, and `$GITHUB_STEP_SUMMARY` reports from compile-time typed Askama templates in `crates/core/templates/`, with optional repo-relative minijinja overrides in `.config/ver.toml` (`changelog.template`, `proposal.template`, `release_notes.template`).

#### Scenario: `$GITHUB_STEP_SUMMARY` renders through `step-summary.md.jinja`

- **WHEN** `ver release --stage-missing` runs with `GITHUB_STEP_SUMMARY` set
- **THEN** it renders the Markdown summary through the compiled `StepSummaryInput` Askama template

### Requirement: `CHANGELOG.md` sections include ISO dates, compare links, and editorial summaries

When `changelog.dates` is enabled (the default), `ver version` SHALL include an ISO `YYYY-MM-DD` release date in each section heading (honoring `SOURCE_DATE_EPOCH` when set), and link the version to the GitHub compare URL when a previous version and GitHub remote exist.
Offline `ver check versions` replay SHALL preserve a valid ISO date from HEAD's heading so open Version PRs remain deterministic across midnight UTC.

#### Scenario: Dated heading with compare link passes replay

- **WHEN** `ver version` runs with `SOURCE_DATE_EPOCH` set on a repository with a GitHub `origin` remote and previous tag `v0.9.0`
- **THEN** `CHANGELOG.md` writes `## demo [0.10.0](https://github.com/acme/demo/compare/v0.9.0...v0.10.0) - YYYY-MM-DD` and offline `ver check versions` passes on a later calendar day

### Requirement: GitHub Releases render structured upgrade notes from `github-release.jinja`

`verctl release` SHALL render each GitHub Release body from `github-release.jinja` (or `release_notes.template`) with auto-shifted `##` category headings, optional editorial summary and headline from `.changeset/RELEASE_HEADER.md`, highlights, and migration notes.
It SHALL also include workspace package tables, artifact verification notes, and a `**Full Changelog**` compare URL when a previous tag exists.

#### Scenario: GitHub Release body includes compare URL and shifted headings

- **WHEN** `ver release` opens a Release for `v0.10.0` following `v0.9.0` with a grouped `CHANGELOG.md` section
- **THEN** the GitHub Release body shifts category headings to `##` and ends with `**Full Changelog**: https://github.com/acme/demo/compare/v0.9.0...v0.10.0`

### Requirement: Prerelease graduation resolves `prerelease_only`, `supersedes`, and `stable_summary`

When graduating a prerelease to stable, `verctl` SHALL omit recovered candidate fragments marked `prerelease_only: true`, omit fragments whose stem appears in an active fragment's `supersedes` list while merging their pull request references onto the superseding bullet, and substitute `stable_summary` when present.
Cycles or self-references in `supersedes` SHALL fail before writing any file.

#### Scenario: Superseded candidate entry merges PR links on graduation

- **WHEN** `rc.1` consumed `.changeset/add-foo.md` (`#10`), `rc.2` consumed `.changeset/rename-foo.md` (`#12`) with `supersedes: [add-foo]` and `stable_summary: "Add Bar API"`, and `rc.2` graduates to stable
- **THEN** the stable changelog section omits `add-foo` and renders `Add Bar API` linking both `#12` and `#10`
