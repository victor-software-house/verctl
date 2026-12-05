# Design: Structured release notes and declarative templates across all Markdown surfaces

## Context

Primary-source analysis across 10 open-source projects and 9 release tools is recorded in `docs/research/2026-12-04-release-notes.md`.
All generated Markdown surfaces in `verctl` (`CHANGELOG.md`, Version PR bodies, GitHub Releases, and `$GITHUB_STEP_SUMMARY`) are projections of one typed release dataset and must render declaratively through minijinja templates (`verctl/AGENTS.md`).

## Decisions

1. **Five declarative minijinja templates in `crates/core/src/assets/`, zero new crate dependencies.**
   Embed stock templates (`changelog.jinja`, `dependency-changelog.jinja`, `changelog-section.jinja`, `version-pr.jinja`, `github-release.jinja`, `step-summary.jinja`) in `verctl-core` and render every surface through typed `Serialize` structs using the existing `minijinja` dependency.
   Format UTC `YYYY-MM-DD` dates with pure integer civil-date arithmetic (reading optional `SOURCE_DATE_EPOCH` for reproducible tests) rather than adding `chrono` or `time` to `verctl-core`.
   - *Alternative considered*: Keep assembling headings, Version PR tables, GitHub Release sections, and `$GITHUB_STEP_SUMMARY` with `formatdoc!` and `writeln!` in Rust.
     That alternative lost because imperative Markdown assembly violates the repository's declarative template rule and blocks per-repository customization.
   - *Override and disable path*: Repositories can override `changelog.template`, `proposal.template`, or `release_notes.template` with a repo-relative `.jinja` file in `.config/ver.toml`, and set `changelog.dates = false` to omit dates from headings.

2. **Backward-compatible Changesets v3 `_:` metadata alongside `verctl:group`.**
   Parse fragment frontmatter through `ctl_core::input::Input` into package bumps plus an optional `_:` mapping (`FragmentMeta` with `#[serde(deny_unknown_fields)]`) supporting `kind`, `scope`, `highlight`, `prerelease_only`, `supersedes`, `stable_summary`, and `migration`.
   Expand `Group` to `Security`, `Breaking`, `Deprecated`, `Removed`, `Added`, `Changed`, `Performance`, and `Fixed` (keeping ungrouped releases as flat lists when no fragment sets a group or breaking mark).
   Reject setting both `verctl:group` and `_: { kind: ... }` on the same fragment, self-superseding fragments, and cycles in `supersedes`.
   - *Alternative considered*: Replace `verctl:group` and break existing fragments.
     That alternative lost because existing repositories already carry plain and `verctl:group` fragments.

3. **Deterministic dates and compare links that survive offline Version PR replay across midnight.**
   `CHANGELOG.md` headings render as `## <name> [<version>](<compare_url>) - YYYY-MM-DD` (omitting the link or date cleanly when no remote/previous tag or date applies).
   `changelog_section_for` and `changelog_versions` accept both legacy `## <name> <version>` and dated/linked headings.
   During offline `check versions` replay (`content/changelog.rs`), verctl extracts the valid ISO `YYYY-MM-DD` date written in HEAD's heading and passes it into the replay template.
   Open Version PRs stay valid across midnight UTC while still failing on invalid or tampered dates.
   - *Alternative considered*: Compute `SystemTime::now()` during offline replay.
     That alternative lost because any Version PR crossing midnight UTC would fail CI replay on the next day.

4. **Three distinct projections (`CHANGELOG.md`, Version PR, GitHub Release) plus declarative `$GITHUB_STEP_SUMMARY`.**
   - Version PR (`version-pr.jinja`): renders a mode banner, package bump summary table, lifted breaking changes and highlights, graduation rollup audit, and collapsible `<details>` previews for multi-package releases.
     It rewrites `closes`/`fixes`/`resolves #N` to `refs #N`, applies multi-stage truncation capped at 60,000 characters (below GitHub's 65,536 limit), and appends the hidden graduation marker.
   - GitHub Release (`github-release.jinja`): optional editorial headline and summary from `.changeset/RELEASE_HEADER.md`, `## Highlights`, auto-shifted `## <Group>` sections with migration blocks, workspace package links, artifact/packslip verification notes, and `**Full Changelog**: <compare_url>`.
   - Step summary (`step-summary.jinja`): renders `AwaitingBootstrap`, `DeferredToOidc`, and `Released` from a typed `StepSummaryInput`, removing all `formatdoc!` and `writeln!` Markdown assembly from `crates/cli/src/presentation/summary.rs`.
   - *Alternative considered*: Copy raw `CHANGELOG.md` sections verbatim into Version PRs and GitHub Releases.
     That alternative lost because multi-crate workspaces overflow PR body limits, bury breaking changes, leave issue-closing keywords active on Version PRs, and omit upgrade context on GitHub Releases.

5. **Contradiction-free prerelease graduation rollup over git-recovered fragments.**
   On graduation (`prerelease(from) && !prerelease(to)`), resolve recovered candidate fragments plus pending fragments in order: drop `prerelease_only: true` entries, and drop entries whose file stem appears in an active entry's `supersedes` list while merging their PR links onto the superseding entry.
   Apply `stable_summary` when set, and pass `{ kept, superseded, prerelease_only }` counts to `version-pr.jinja`.
   - *Alternative considered*: Archive candidate files in a `.changeset/pre/` directory.
     That alternative lost because `verctl` already recovers consumed candidate fragments deterministically from first-parent git history with zero extra tracked state files.
