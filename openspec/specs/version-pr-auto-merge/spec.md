# `version-pr-auto-merge` Specification

## Purpose

Who merges the Version PR: GitHub auto-merge for prerelease-only Version PRs when opted in, and a person for every stable, promotion, or mixed Version PR.

## Requirements

### Requirement: Unconditional Version PR auto-merge stays removed

`verctl bump` SHALL refuse `--auto-merge` as an unknown argument.
Neither the reusable release workflow nor `actions/version-pr` SHALL declare an unconditional `auto-merge` input.

#### Scenario: The removed flag

- **WHEN** an operator runs `verctl bump --pr --auto-merge`
- **THEN** verctl exits non-zero with clap's unexpected-argument error before it reads a fragment or writes a file

#### Scenario: A caller that still passes the removed input

- **WHEN** a caller workflow passes `auto-merge: true` to `victor-software-house/verctl/.github/workflows/release.yml`
- **THEN** GitHub refuses the run because the workflow declares no `auto-merge` input

### Requirement: Prerelease-only Version PRs support guarded auto-merge

`verctl bump --pr --auto-merge-prerelease` (`VERCTL_AUTO_MERGE_PRERELEASE`) SHALL enable GitHub auto-merge when every package in the bump plan targets a semver prerelease version.
`--no-auto-merge-prerelease` SHALL override `--auto-merge-prerelease` and SHALL carry no environment binding.
The reusable release workflow SHALL default `auto-merge-prerelease` to `true` and pass `VERCTL_AUTO_MERGE_PRERELEASE` only when an App token is minted; `actions/version-pr` SHALL default `auto-merge-prerelease` to `false`.

Before writing any file or calling GitHub to push, a prerelease-only plan SHALL refuse `--auto-merge-prerelease` without `--pr`, refuse a token equal to `VERCTL_JOB_TOKEN`, and refuse a base branch without a `required_status_checks` ruleset.
When the base branch has a `merge_queue` ruleset, auto-merge SHALL omit `mergeMethod`, `commitHeadline`, and `commitBody`; otherwise it SHALL use `SQUASH` with `<title> (#<number>)` and the pull request body.

#### Scenario: Merge queue branch with prerelease-only plan

- **WHEN** `verctl bump --pr --auto-merge-prerelease` runs with an App token on a prerelease-only plan targeting a branch with `required_status_checks` and `merge_queue`
- **THEN** verctl enables auto-merge through `enablePullRequestAutoMerge` without squash fields and reports `auto_merge: enabled`

#### Scenario: Job token refused before any write

- **WHEN** `verctl bump --pr --auto-merge-prerelease` runs on a prerelease-only plan with `VERCTL_JOB_TOKEN` equal to `GITHUB_TOKEN`
- **THEN** verctl exits non-zero before modifying any manifest, changelog, or fragment

### Requirement: Stable, promotion, and mixed Version PRs stay human-merged

`verctl bump --pr --auto-merge-prerelease` SHALL NOT enable auto-merge when the plan is empty or includes any non-prerelease target version.
When updating an open Version PR whose auto-merge is already armed for a non-prerelease or mixed plan, verctl SHALL call `disablePullRequestAutoMerge` and report `auto_merge: disabled`.

#### Scenario: Updating an armed prerelease PR to stable disarms auto-merge

- **WHEN** an open Version PR has auto-merge enabled and `verctl bump --pr --promote --auto-merge-prerelease` updates it to a stable version
- **THEN** verctl calls `disablePullRequestAutoMerge` and reports `auto_merge: disabled`

#### Scenario: Mixed plan never arms auto-merge

- **WHEN** a bump plan moves one package to `0.2.0-rc.1` and another to `1.0.1`
- **THEN** verctl leaves auto-merge unset on the opened Version PR
