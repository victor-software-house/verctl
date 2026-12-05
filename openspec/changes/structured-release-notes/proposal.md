# Structured release notes and declarative templates across all Markdown surfaces

Queue row: `VER-179`

## Motivation

`verctl` previously rendered only individual changelog bullets and `Updated dependencies:` entries from minijinja templates, while `CHANGELOG.md` headings, Version PR bodies, GitHub Release descriptions, and `$GITHUB_STEP_SUMMARY` reports were assembled in Rust strings.
That left four gaps across the release surfaces:

1. `CHANGELOG.md` headings lacked ISO `YYYY-MM-DD` release dates, previous-tag compare links, expanded semantic categories (`Added`, `Changed`, `Performance`, `Fixed`, `Deprecated`, `Removed`, `Security`, `Breaking`), and optional editorial summaries.
2. Version PR bodies dumped raw concatenated changelogs with no package bump summary table, no above-the-fold breaking-change or highlight callout, no collapsible `<details>` sections on multi-package workspaces, and no closing-keyword neutralization (`closes #N` -> `refs #N`).
3. GitHub Release descriptions copied raw `CHANGELOG.md` sections verbatim with no auto-shifted headings, highlights, workspace package table, artifact verification notes, or `Full Changelog` compare URL.
4. Prerelease graduations replayed raw candidate fragments verbatim, leaking contradictory intermediate notes into stable releases.

## Changes

1. Parse optional Changesets v3 `_:` fragment metadata (`kind`, `scope`, `highlight`, `prerelease_only`, `supersedes`, `stable_summary`, `migration`), expand `Group` to all eight semantic headings, ignore guide files (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `RELEASE_HEADER.md`), and read optional `.changeset/RELEASE_HEADER.md`.
2. Ship compile-time typed Askama templates in `crates/core/templates/` (`changelog-entry.md.jinja`, `dependency-changelog.md.jinja`, `changelog-section.md.jinja`, `version-pr.md.jinja`, `version-pr-plain.md.jinja`, `github-release.md.jinja`, and `step-summary.md.jinja`), using minijinja only for user-supplied runtime overrides and removing all Markdown assembly from Rust.
3. Add optional repo-relative template overrides on `[changelog]`, `[proposal]`, and `[release_notes]` in `.config/ver.toml`, deterministic ISO `YYYY-MM-DD` release dates (honoring `SOURCE_DATE_EPOCH` and preserved across midnight during offline Version PR replay), and previous-tag compare URLs.
4. Upgrade Version PR body rendering with a mode banner, package bump summary table, lifted breaking changes and highlights, graduation rollup audit, and collapsible multi-package `<details>` blocks.
   Neutralize issue-closing keywords and apply multi-stage 60,000-character truncation below GitHub's 65,536-character cap.
5. Upgrade GitHub Release rendering with optional editorial headlines and summaries, auto-shifted heading levels, highlights, migration blocks, workspace package tables, packslip/attestation verification notes, and full compare URLs.
6. Implement contradiction-free prerelease graduation rollups (`prerelease_only`, acyclic `supersedes` with merged PR links, and `stable_summary`) coordinated with `VER-178`.
