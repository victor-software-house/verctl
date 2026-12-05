## ADDED Requirements

### Requirement: Structured Version PR bodies render declaratively from `version-pr.md.jinja`

`verctl version --pr` SHALL render Version PR bodies from the compiled `version-pr.md.jinja` template (or `proposal.template`) with a bump summary table, prerelease or graduation banner, `### Highlights` at the top, and per-package changelog previews (inline for one package, collapsible `<details>` for multiple packages).

#### Scenario: Multi-package Version PR uses summary table, collapsible details, and bottom Breaking Changes

- **WHEN** a Version PR bumps `core` from `0.8.0` to `0.9.0` with a breaking entry and `cli` from `0.4.0` to `0.4.1`
- **THEN** the rendered Version PR body includes the package bump summary table, wraps each package changelog inside a `<details>` block, and places `### Breaking Changes` at the bottom

### Requirement: Breaking callouts, rollup audits, closing-keyword neutralization, and truncation

Version PR rendering SHALL lift `### Breaking Changes` at the bottom only on multi-package or truncated pull requests, and show a collapsible `<details>` prerelease rollup audit only when fragments were superseded or omitted as `prerelease_only`.
It SHALL rewrite `closes`/`fixes`/`resolves #N` to `refs #N` inside previews and truncate within GitHub's 65,536-character cap.

#### Scenario: Closing keywords are neutralized in Version PR previews

- **WHEN** a fragment body contains `Fixes #42 and closes #99`
- **THEN** the Version PR body rewrites them to `refs #42 and refs #99` while leaving `CHANGELOG.md` unchanged
