---
verctl: minor
---

Render all generated Markdown surfaces (`CHANGELOG.md` sections, Version PR bodies, GitHub Releases, and `$GITHUB_STEP_SUMMARY`) declaratively from compile-time typed Askama templates, with minijinja reserved for runtime user overrides.
Add ISO `YYYY-MM-DD` release dates, GitHub compare links, and eight ordered fragment categories (`Added`, `Changed`, `Performance`, `Fixed`, `Deprecated`, `Removed`, `Security`, `Breaking`).
Support `_:` fragment metadata (`kind`, `scope`, `highlight`, `prerelease_only`, `supersedes`, `stable_summary`, `migration`), `.changeset/RELEASE_HEADER.md`, and contradiction-free prerelease graduation rollups.
Render structured Version PR bump tables with `refs #N` keyword neutralization, and support optional template overrides (`changelog.template`, `proposal.template`, `release_notes.template`, `release_notes.headline`).
