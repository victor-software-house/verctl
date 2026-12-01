# Proposal: Close stale Version PR when nothing is pending

## Why

When two pushes to the default branch race in the release workflow, an earlier run can open a `verctl/release/<base>` pull request right before a release commit merges and consumes the pending fragments.
The next run sees no pending fragments and currently returns `no-op`, leaving the stale Version PR open with a tree identical to the default branch until an operator closes it by hand ([VER-143][ledger]).

## What Changes

1. Add `verctl_github::close_pr` to post an explanatory comment on a pull request and set its state to `closed`.
2. Add `verctl_release::release::close_stale_pr` to find any open `verctl/release/<base>` pull request, post a comment naming the current default-branch commit (`HEAD`), and close it.
3. Update `verctl version --pr` (when not `--dry-run` and a GitHub token is present) to call `close_stale_pr` when no fragments are pending, reporting the closed URL under `closed_pr` in JSON and `closed` in pretty output.
4. Update operator instructions, the bundled skill, `AGENTS.md`, and tests (unit + end-to-end CLI with wiremock).

## Impact

- Non-breaking addition to `verctl-github`, `verctl-release`, and `VersionReport` (`closed_pr` is omitted from JSON when `None`).
- Local `verctl version --pr` runs without a token and with no pending fragments stay `no-op`.

[ledger]: ../../../../tasks.yaml
