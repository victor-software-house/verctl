# Tasks: Structured release notes and declarative templates across all Markdown surfaces

## 1. Core fragment metadata, config, and declarative templates

- [x] 1.1 Expand `Group` (8 categories + aliases), add `FragmentMeta` (`_:` namespace) and `ReleaseHeader` (`.changeset/RELEASE_HEADER.md`), ignore guide files in `is_fragment_path`, and validate metadata and `supersedes` in `crates/core/src/versioning/fragment.rs`.
  Proof: Implemented in `crates/core/src/versioning/fragment.rs` with unit/integration coverage in `crates/cli/tests/it/fragment.rs`.
- [x] 1.2 Add compile-time typed Askama templates in `crates/core/templates/` (`changelog-entry.md.jinja`, `dependency-changelog.md.jinja`, `changelog-section.md.jinja`, `version-pr.md.jinja`, `version-pr-plain.md.jinja`, `github-release.md.jinja`, `step-summary.md.jinja`) with `#[derive(Template)]` structs, shared minijinja override helper, and pure-Rust UTC date formatting in `crates/core/src/versioning/changelog.rs`.
  Proof: Implemented in `crates/core/templates/*.md.jinja`, `crates/core/src/versioning/changelog.rs`, and `crates/core/src/versioning/changelog/templates.rs`, with `insta` file snapshots in `crates/cli/tests/it/snapshots/`.
- [x] 1.3 Add optional template overrides and `changelog.dates` / `[release_notes]` config fields in `crates/core/src/config/sections.rs` and `crates/core/src/config/validate.rs`.
  Proof: Implemented with `#[garde(inner(custom(inside_the_repo)))]` validation in `crates/core/src/config/sections.rs` and `crates/core/src/config.rs`.

## 2. Rollups, Version PRs, GitHub Releases, offline replay, and job summaries

- [x] 2.1 Refactor `crates/release/src/versioning/release.rs` to render `CHANGELOG.md` sections via `changelog-section.jinja`, parse dated and compare-linked headings, compute compare URLs, and resolve contradiction-free prerelease graduation rollups (`prerelease_only`, `supersedes`, `stable_summary`).
  Proof: Implemented in `crates/release/src/versioning/release.rs`, `notes.rs`, and `rollup.rs` with tests in `crates/cli/tests/it/candidates.rs` and `release.rs`.
- [x] 2.2 Upgrade `crates/release/src/versioning/release/body.rs`, `pr.rs`, and `crates/cli/src/commands/version.rs` to render structured Version PR bodies via `version-pr.jinja` with bump table, breaking/highlight callouts, collapsible multi-package `<details>`, closing-keyword neutralization (`refs #N`), and multi-stage truncation.
  Proof: Implemented in `crates/release/src/versioning/release/body.rs` and `crates/cli/src/commands/version.rs` with snapshots in `crates/cli/tests/it/release.rs`.
- [x] 2.3 Upgrade `crates/release/src/publish/assets.rs` to render GitHub Release titles and bodies via `github-release.jinja` with optional headline, summary, shifted headings, workspace package table, verification notes, and compare URL.
  Proof: Implemented in `crates/release/src/versioning/release/notes.rs` and `crates/release/src/publish/assets.rs` with snapshot in `crates/cli/tests/it/release.rs`.
- [x] 2.4 Update `crates/release/src/checks/content/changelog.rs` to preserve valid ISO release dates from HEAD during offline replay, and migrate `crates/cli/src/presentation/summary.rs` onto `step-summary.jinja`.
  Proof: Implemented in `crates/release/src/checks/content/changelog.rs`, `content.rs`, and `crates/cli/src/presentation/summary.rs` with cross-midnight replay test in `crates/cli/tests/it/candidates.rs`.

## 3. Docs, changeset, and validation

- [x] 3.1 Update operator templates and committed renders (`skills/verctl/SKILL.md`, `crates/cli/src/instructions.md`), `.changeset/`, `tasks.yaml` (`VER-179` plan link and queued rename task), and validate locally and in CI.
  Proof: Updated `.config/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`, `.config/operator/instructions.md.jinja`, `crates/cli/src/instructions.md`, `.changeset/structured-release-notes.md`, and `tasks.yaml`.
