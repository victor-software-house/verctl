## ADDED Requirements

### Requirement: `version --pr` closes an open Version PR when no fragments are pending

When `verctl version --pr` runs without `--dry-run`, finds no pending fragments, and can resolve a token, GitHub remote, and base branch, it SHALL look up any open `verctl/release/<base>` pull request.
If one is open and `HEAD` contains its base commit, it SHALL post a comment naming the base branch and `HEAD` commit SHA, close the pull request, and report its URL under `closed_pr` in JSON (`closed` in pretty output).

#### Scenario: Stale Version PR closed after release lands

- **WHEN** an open `verctl/release/main` pull request exists on GitHub, `main` has no pending fragments at commit `HEAD`, and `verctl version --pr` runs with `GITHUB_TOKEN`
- **THEN** verctl posts a comment on that pull request naming `main` and the `HEAD` commit SHA, closes the pull request, and reports `"closed_pr"` in `--format json`

#### Scenario: No open Version PR when nothing is pending

- **WHEN** no open `verctl/release/main` pull request exists, no fragments are pending, and `verctl version --pr` runs with `GITHUB_TOKEN`
- **THEN** verctl posts no comment, closes nothing, and reports `no-op`

### Requirement: Stale PR cleanup guards local runs and out-of-order pushes

If `HEAD` does not contain the open pull request's base commit, or if no token, GitHub remote, or base branch can be resolved, `verctl version --pr` SHALL return `no-op` without error.
GitHub API errors during lookup, commenting, or closing SHALL fail the run.

#### Scenario: Out-of-order older run leaves live Version PR open

- **WHEN** an open `verctl/release/main` pull request has a base commit not contained in `HEAD`, and `verctl version --pr` runs with `GITHUB_TOKEN`
- **THEN** verctl posts no comment, does not close the pull request, and reports `no-op`
