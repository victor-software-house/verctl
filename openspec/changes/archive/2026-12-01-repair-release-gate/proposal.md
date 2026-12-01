# Proposal: Admit release-repair pull requests through the release gate

## Why

When a release stops mid-way (for example on a crates.io publish-age cooldown), repairing it often requires merging a pull request that bumps a `verctl` pin or updates `.github/workflows/release.yml`.
Today those repair pull requests fail `verctl check registry` unless they carry `verctl: bypass-gate`, a label meant for releases that can never complete ([VER-146][ledger]).

## What Changes

1. Add `gate::REPAIR_LABEL = "verctl: repair-release"` and a `Gate::Repairing { pending }` variant (`"state": "repairing"` in JSON).
2. Enforce a non-package diff guard on `verctl: repair-release`: every path changed since the default-branch merge-base must be release/CI plumbing (`.github/workflows/`, `.ctl/`, `.config/mise/`, `mise*.toml`, `mise*.lock`, `.miserc.toml`, `mise-tasks/`, `tasks/`, `actions/`, `.copier-answers.yml`).
   Any fragment, package manifest, changelog, lockfile, or source file edit fails the check.
3. Keep `verctl: repair-release` scoped to the release gate alone: other `registry` proofs (such as missing owners) still fail.
4. Update `Gate::failures()`, operator instructions, the bundled skill, `AGENTS.md`, `README.md`, unit tests, and CLI integration tests.

## Impact

- **BREAKING** library change: adds `Gate::Repairing { pending }` to the exhaustive `gate::Gate` enum (covered by a `patch!` changeset on `0.8.6-rc.x`).
- Unlabelled pull requests and repair-labelled pull requests that edit package files remain blocked while a default-branch release is incomplete.

[ledger]: ../../../../tasks.yaml
