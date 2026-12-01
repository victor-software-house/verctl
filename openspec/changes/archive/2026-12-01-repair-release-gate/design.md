# Design: Admit release-repair pull requests through the release gate

## Decisions

1. **Dedicated `verctl: repair-release` label plus a non-package diff guard.**
   - Separates routine release-plumbing repairs (such as bumping a `verctl` pin or fixing `release.yml`) from `verctl: bypass-gate` (permanent override for a release that can never complete).
   - Alternative 1: label with no diff guard. Rejected because an accidental source or manifest change could slip past the gate under a repair label.
   - Alternative 2: automatic path allowlist with no label. Rejected because workflow or config changes during a broken release should carry explicit operator intent.
2. **Release-plumbing allowlist with explicit package-artifact denials.**
   - Reads `verctl_git::MergeBase::read(root, &git::release_branch_candidates())` and fails closed when no merge-base exists.
   - Denies any path under `.changeset/`, any declared package manifest (`spec.path`) or changelog (`spec.changelog_path`), and any standard ecosystem manifest/lockfile (`Cargo.toml`, `Cargo.lock`, `package.json`, `bun.lock`, `bun.lockb`, `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `pyproject.toml`, `uv.lock`, `poetry.lock`, `pdm.lock`, `go.mod`, `go.sum`, `VERSION`).
   - Admits only release/CI plumbing paths: `.github/workflows/`, `.github/workflow-policy/`, `.github/actionlint.yaml`, `.ctl/`, `.config/mise/`, `mise.toml`, `mise.*.toml`, `mise.lock`, `mise.*.lock`, `.miserc.toml`, `mise-tasks/`, `tasks/`, `actions/`, and `.copier-answers.yml`.
3. **Distinct `Gate::Repairing` variant (`"state": "repairing"`).**
   - Emits an informational notice per pending release naming `verctl: repair-release` so CI logs and JSON reports distinguish repair runs from `bypassed` runs.
   - If a pull request carries both `verctl: bypass-gate` and `verctl: repair-release`, `verctl: bypass-gate` wins.
   - If a pull request carries `verctl: repair-release` and touches any disallowed path, `check registry` fails with an error naming the disallowed paths.
