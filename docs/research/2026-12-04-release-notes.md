# Structured release notes across changelogs, Version pull requests, and GitHub Releases

Status: research analysis, 2026-12-04.
Queue row: `VER-179`.

## Contents

- [1. Summary](#1-summary)
- [2. Cross-project comparison](#2-cross-project-comparison)
- [3. Release tool capabilities and limits](#3-release-tool-capabilities-and-limits)
- [4. Three projections of one dataset](#4-three-projections-of-one-dataset)
- [5. Fragment metadata and prerelease rollups](#5-fragment-metadata-and-prerelease-rollups)
- [6. Pitfalls to avoid](#6-pitfalls-to-avoid)
- [7. Design targets for verctl](#7-design-targets-for-verctl)
- [8. Sources](#8-sources)

## 1. Summary

Primary-source review of 10 open-source projects and 9 release tools shows one clear pattern.
Top projects treat `CHANGELOG.md`, Version pull request descriptions, and GitHub Release descriptions as three distinct projections of one structured dataset.
Copying raw changelog text into all three surfaces hurts readability and hits GitHub size limits on multi-crate workspaces.

1. `CHANGELOG.md` is the durable archive.
   It keeps reverse-chronological ISO 8601 dates, semantic headings, message-first bullets, trailing pull request links, and tag compare links.
   It drops ephemeral install tables and full contributor rosters.
2. A Version pull request description is a reviewer surface.
   It opens with a version-bump table, compatibility status, breaking-change warnings, and a publish checklist.
   Per-package changelogs sit inside collapsible `<details>` blocks with deterministic truncation under GitHub's 65,536-character cap.
3. A GitHub Release description is a user upgrade surface.
   It opens with an optional summary and upgrade risk line, followed by security advisories and breaking changes with migration steps.
   Install commands, artifact checksums, new contributors, and the full compare link sit at the bottom.

## 2. Cross-project comparison

| Project | Category grouping | Breaking and migration pattern | Link and credit placement | Distinct surfaces |
|:--|:--|:--|:--|:--|
| Astral `uv` and `ruff` | Ordered label-mapped sections (`Breaking changes`, `Enhancements`, `Preview features`, `Performance`, `Bug fixes`, `Documentation`) | Lead upgrade-risk line; each breaking item gives bold headline, prior behavior, new behavior, and opt-out | Message first, trailing pull request link; `uv` disables changelog contributor rosters | `CHANGELOG.md` stores curated notes; `cargo-dist` adds install, download table, and attestation blocks on GitHub Releases |
| Ghostty | `Security`, `Highlights`, `System Requirements`, `Breaking Changes`, `Deprecations`, subsystem-grouped `Full Changelog` | Dedicated breaking and deprecation sections with exact config migration snippets | Summary counts at top; pull request numbers at end of bullets | Tagged releases live as rich web pages; GitHub Releases tracks nightly `tip` only |
| Biome | SemVer-only Changesets (`Patch Changes`, `Minor Changes`, `Major Changes`) | No structural separation outside Major; relies on prose inside fragments | Metadata-first bullets (`[#13387] [sha] Thanks @user! - ...`) | Same raw output pasted across `CHANGELOG.md`, Version pull request (55,920 chars on `#13622`), and GitHub Release |
| Oxc | Conventional groups (`BREAKING CHANGES`, `Features`, `Bug Fixes`, `Performance`, `Documentation`) | Top `BREAKING CHANGES` section plus inline `[**BREAKING**]` tag | Short hash, scope prefix, message, trailing pull request and author | Workspace `crates/CHANGELOG.md` indexes per-crate changelogs that link back to full release notes |
| Bun | Feature-first narrative blog with benchmark tables and config diffs | Inline before-and-after code blocks | Compact contributor list on GitHub Release | GitHub Release is a compact pointer with install commands and a blog link |
| Cargo and Rust | Cargo: `Added`, `Changed`, `Fixed`, `Nightly only`, `Documentation`, `Internal`; Rust: domain areas | Explains prior behavior, future hard-error timeline, and RFC links | Trailing multi-pull-request links; compare URL under each Cargo heading | Cargo book changelog with deep anchors |
| Zed | Opening summary, domain-grouped `Features`, then `Bug Fixes` | Inline action notes when user steps are needed | Multiple related pull requests folded into one bullet; external credits only | Script extracts `Release Notes:` sections from pull requests and filters `- N/A` |
| Linear | Date-headed product highlights followed by scoped single-line fixes | Inline behavior-change notices | User-facing outcomes only; no commit hashes | Separates headline launches from rolling minor fixes |

## 3. Release tool capabilities and limits

### Keep a Changelog 1.1.0

- Uses `## [X.Y.Z] - YYYY-MM-DD`, `[YANKED]` tags, and bottom reference compare links.
- Defines six canonical headings: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, and `Security`.
- Omits empty sections and rejects raw commit-log dumps.

### `git-cliff`

- Renders Tera templates with ordered `commit_parsers`, `protect_breaking_commits`, and `group_by_scope`.
- Enriches commits with GitHub pull request numbers, titles, and first-time contributor flags (`is_first_time`).
- Depends on commit messages rather than explicit fragments, so multi-commit features and prerelease rewrites need manual discipline.

### `release-please`

- Wraps multi-package pull request notes in `<details><summary>pkg: version</summary>` blocks.
- Guards GitHub's 65,536-character cap by writing overflow notes to `release-notes.md` on a companion branch.
- Rewrites `, closes #123` to `, refs #123` so merging a Release pull request never closes issues by accident.

### Changesets v3 and `changesets/action`

- Reserves the `_:` frontmatter key for structured metadata (`author`, `commit`, `pr`) outside package bump rows.
- Ignores repository guide files (`README.md`, `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`) inside `.changeset/`.
- Adds customizable bullet templates in `@changesets/changelog-github` so prose can precede links, but still hardcodes only `Major`, `Minor`, and `Patch Changes` headings.
- Moves consumed prerelease fragments into `.changeset/pre/` and replays them all on `mode: "exit"`.
  Maintainers must delete obsolete files in `.changeset/pre/` by hand, or superseded candidate notes leak into stable releases.
- Truncates Version pull request bodies at 60,000 characters in two stages and shows a banner during prerelease mode.

### `release-drafter`

- Supports `exclusive` categories, `pre-exclude` filters, and `collapse-after: N` thresholds that wrap noisy sections in `<details>`.
- Folds repeated updates (such as dependency bumps) into one bullet via `group-changes` regex captures.
- Escapes unsafe Markdown and `@mentions` in titles and generates `$NEW_CONTRIBUTORS` and compare links.

### `cargo-dist` and `oranda`

- `cargo-dist` extracts the package section from `CHANGELOG.md` under `## Release Notes`, then appends install commands, a sorted download table with checksums, and `gh attestation verify` instructions.
- `oranda` reads GitHub Releases and `dist-manifest.json` to render static release pages.

### `knope`, `changie`, and `release-plz`

- `knope` splits each fragment into a first-line headline plus optional detail paragraphs and shifts heading levels automatically between `CHANGELOG.md` (`####`) and GitHub Releases (`###`).
- `changie` stores typed fragment fields (`kind`, `component`, `custom`), supports per-release header and footer files, and offers `--remove-prereleases` to collapse candidate sections on graduation.
- `release-plz` leads Version pull requests with a `pkg: old -> new` summary, inline `cargo-semver-checks` status, a top breaking-change callout, collapsed per-crate changelogs, and 65,536-character truncation.

## 4. Three projections of one dataset

One typed `ReleasePlan` intermediate representation should feed three minijinja templates.

### `CHANGELOG.md`

- Heading: `## [0.2.0] - 2026-12-04` with footnote compare links `[0.2.0]: https://.../compare/v0.1.3...v0.2.0`.
- Optional short lead summary paragraph for minor or major releases.
- Ordered non-empty sections: `Security`, `Breaking Changes`, `Deprecations`, `Added`, `Changed`, `Performance`, `Fixed`, `Documentation`.
- Message-first bullets with optional bold scope (`**core**: ...`) and trailing pull request link `([#412](...))`.
- No install tables or full contributor rosters.

### Version pull request description

- Mode banner when prerelease mode is active or graduating to stable.
- Summary table: package, current version, next version, bump kind, publish target, and SemVer check outcome.
- Breaking changes lifted above the fold.
- Prerelease rollup audit when graduating: kept, superseded, and prerelease-only counts.
- Publish order and verification checklist.
- Per-package rendered changelogs inside collapsible `<details>` blocks.
- Multi-stage truncation capped at 60,000 characters: keep the table, breaking callout, and checklist first, then drop `<details>` previews and link to the changelog diff.
- Rewrite closing keywords (`closes #N`, `fixes #N`) to `refs #N` inside pull request previews.

### GitHub Release description

- Auto-shifted heading levels (`##` for categories because the Release title carries the version).
- Optional headline and executive summary or upgrade-risk statement.
- `## Highlights` for promoted items, then `## Security` and `## Breaking Changes` with before-and-after migration blocks.
- Categorized sections with optional collapse thresholds for low-signal groups.
- Optional install commands, workspace package links, and artifact or provenance verification notes.
- `## New Contributors`, external credits (excluding bots), and `**Full Changelog**: <compare-url>`.

## 5. Fragment metadata and prerelease rollups

Backward-compatible `.changeset/*.md` files can support an optional reserved `_:` YAML block (matching Changesets v3):

```yaml
---
"demo-core": minor
"demo": minor
_:
  kind: breaking          # security | breaking | deprecate | feat | perf | fix | docs | internal
  scope: core             # optional subsystem prefix
  highlight: true         # promote into GitHub Release highlights
  prerelease_only: false  # omit from stable rollup on graduation
  supersedes:             # fragment IDs replaced by this entry
    - add-old-api
  stable_summary: "Add Bar API"
  migration: |
    Replace `OldConfig { ... }` with `Config::builder().build()`.
---

Rename `Foo` to `Bar`

Additional context or code snippets follow after a blank line.
```

### Contradiction-free stable graduation

1. Plain fragments without `_:` stay valid.
   Default `kind` maps `major` to `breaking`, `minor` to `feat`, and `patch` to `fix` (configurable for `0.x` crates).
2. During prereleases (`0.2.0-rc.1`, `0.2.0-rc.2`), each candidate renders only new fragments and archives consumed files under `.changeset/pre/`.
3. On stable graduation (`0.2.0`), verctl loads `.changeset/pre/*.md` plus pending fragments and resolves the rollup graph:
   - Drop fragments with `prerelease_only: true` from stable notes.
   - Omit any fragment whose ID appears in an active fragment's `supersedes` list, merging its pull request reference into the superseding bullet.
   - Render `stable_summary` when present so release candidates show the candidate delta ("Rename `Foo` to `Bar`") while the stable release shows the net delta since the last stable tag ("Add `Bar` API").
   - Optionally collapse intermediate `0.2.0-rc.*` headings in `CHANGELOG.md` into the single `0.2.0` section (`changelog_prereleases: collapse_on_stable`), while keeping candidate GitHub Releases immutable.
4. `verctl check` validates fragment metadata in CI: valid `kind`, acyclic `supersedes` references, and ignored guide files (`README.md`, `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`).

## 6. Pitfalls to avoid

- Flat SemVer-only bullet walls (`Patch Changes` mixing features, docs, and fixes).
- Metadata-before-message bullets that push the change text 60 columns right.
- Burying breaking changes inside generic `Changed` lists without migration steps.
- Dumping raw multi-crate changelogs into Version pull requests without a summary table or 60,000-character truncation budget.
- Leaving `closes #123` active inside Version pull request previews.
- Replaying contradictory candidate fragments ("Added Foo", "Fixed crash in Foo", "Renamed Foo to Bar") into stable release notes.
- Rendering empty headings, bot noise in contributor rosters, or unescaped HTML and `@mentions`.

## 7. Design targets for verctl

1. Parse optional `_:` fragment metadata and optional `.changeset/RELEASE_HEADER.md` in `crates/core/src/versioning/`, keeping all existing fragments valid.
2. Replace bare changelog concatenation with three typed minijinja templates (`changelog`, `version-pr`, `github-release`) sharing one `ReleasePlan` context.
3. Add ISO 8601 release dates, previous-tag compare URLs, expanded semantic groups, and auto-shifted heading depth.
4. Add collapsible multi-package `<details>` previews, SemVer status column, closing-keyword neutralization, and 60,000-character multi-stage truncation in Version pull requests.
5. Add deterministic prerelease graduation rollups (`prerelease_only`, `supersedes`, `stable_summary`, and configurable `CHANGELOG.md` candidate collapsing), coordinated with `VER-178`.

## 8. Sources

- [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/)
- [Astral `uv` `pyproject.toml`](https://github.com/astral-sh/uv/blob/03d0f8f8fec327067e9295136b3308018d76faee/pyproject.toml#L66-L101) and [`CHANGELOG.md`](https://github.com/astral-sh/uv/blob/03d0f8f8fec327067e9295136b3308018d76faee/CHANGELOG.md#L1-L90)
- [Astral `uv` 0.13.0](https://github.com/astral-sh/uv/releases/tag/0.13.0) and [`ruff` 0.17.0](https://github.com/astral-sh/ruff/releases/tag/0.17.0)
- [`zanieb/rooster`](https://github.com/zanieb/rooster/blob/36f8166e1f52fea7175708e79fb89e2a4c2a6095/README.md#L1-L72)
- [Ghostty 1.4.0 release notes](https://github.com/ghostty-org/website/blob/14e7b544c44cad9d08235814baae9512df8b55ef/docs/install/release-notes/1-4-0.mdx#L1-L475)
- [Biome `CHANGELOG.md`](https://github.com/biomejs/biome/blob/9d3f750b8931f697f5839bdc2a033bfd8cccfe97/CHANGELOG.md#L1-L180) and [PR #13622](https://github.com/biomejs/biome/pull/13622)
- [Oxc `crates/CHANGELOG.md`](https://github.com/oxc-project/oxc/blob/a90acf1b6b336b0b35691d7530c421c699b9dc6f/crates/CHANGELOG.md#L1-L100)
- [Bun v1.4.4 release](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.4) and [blog post](https://bun.com/blog/bun-v1.4.4)
- [Cargo Book `CHANGELOG.md`](https://github.com/rust-lang/cargo/blob/188274cc81de4dd5659d81b0107571d337f3f584/doc/book/src/CHANGELOG.md#L1-L180) and [Rust `RELEASES.md`](https://github.com/rust-lang/rust/blob/131d621014c34153296887977701462d25f397de/RELEASES.md#L1-L120)
- [Zed `draft-release-notes`](https://github.com/zed-industries/zed/blob/2593960ff06b1f3e6ad5338b607400621e523d49/script/draft-release-notes#L1-L160)
- [Linear Changelog](https://linear.app/changelog)
- [`git-cliff` GitHub Keep a Changelog example](https://github.com/orhun/git-cliff/blob/863f6d922f52bb665db5bf680289a6fb727caa5e/examples/github-keepachangelog.toml#L1-L105)
- [`release-please` PR body](https://github.com/googleapis/release-please/blob/818e766791348adde830353b4f518a635a391ff7/src/util/pull-request-body.ts#L68-L93) and [overflow handler](https://github.com/googleapis/release-please/blob/818e766791348adde830353b4f518a635a391ff7/src/util/pull-request-overflow-handler.ts#L22-L98)
- [Changesets v3 frontmatter](https://github.com/changesets/changesets/blob/38ee0a85bbf6975e1846a97013e370c1aec790df/packages/parse/src/frontmatter.ts#L1-L31), [prereleases](https://changesets.dev/guide/prereleases), and [`changesets/action`](https://github.com/changesets/action/blob/615034bb14e5d240e559f941ce9769beb5e14fb0/src/run.ts#L276-L329)
- [`release-drafter`](https://github.com/release-drafter/release-drafter/blob/d09b67dde108bc4782d4da644b46c841d105d991/README.md#L128-L205)
- [`cargo-dist` announce composer](https://github.com/axodotdev/cargo-dist/blob/932e11565df0e03f7abb99efd01b21adcb169a10/cargo-dist/src/announce.rs#L181-L246)
- [`knope` release notes](https://github.com/knope-dev/knope/blob/953f18d4026d4c7fa68a92c0dd033fe6ba65acac/docs/src/content/docs/reference/Concepts/release-notes.md#L22-L123)
- [`changie` batch command](https://github.com/miniscruff/changie/blob/ac7ea5b50f812092dc7c8dad25158132e465f62c/cmd/batch.go#L22-L125)
- [`release-plz` PR body](https://github.com/MarcoIeni/release-plz/blob/937c8c1eb5708fc7239889f6e4a5445275769769/crates/release_plz_core/src/pr.rs#L8-L41)
