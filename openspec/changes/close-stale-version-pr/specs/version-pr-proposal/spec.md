## ADDED Requirements

### Requirement: `version --pr` closes an open Version PR when no fragments are pending

When `verctl version --pr` runs without `--dry-run`, finds no version-changing or contributing fragments, and a GitHub token is set, it SHALL look up any open `verctl/release/<base>` pull request.
If one is open, it SHALL post a comment naming the base branch and `HEAD` commit SHA, close the pull request, and report its URL under `closed_pr` in JSON (`closed` in pretty output).
If none is open, or if no token is set, it SHALL return `no-op` without error.

#### Scenario: Stale Version PR closed after release lands

- **WHEN** an open `verctl/release/main` pull request exists on GitHub, `main` has no pending fragments at commit `HEAD`, and `verctl version --pr` runs with `GITHUB_TOKEN`
- **THEN** verctl posts a comment on that pull request naming `main` and the `HEAD` commit SHA, closes the pull request, and reports `"closed_pr"` in `--format json`

#### Scenario: No open Version PR when nothing is pending

- **WHEN** no open `verctl/release/main` pull request exists, no fragments are pending, and `verctl version --pr` runs with `GITHUB_TOKEN`
- **THEN** verctl posts no comment, closes nothing, and reports `no-op`
