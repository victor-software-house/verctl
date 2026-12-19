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
The reusable release workflow SHALL default `auto-merge-prerelease` to `true` when an App token is minted; `actions/version-pr` SHALL default it to `false`.

#### Scenario: Merge queue branch with prerelease-only plan

- **WHEN** `verctl bump --pr --auto-merge-prerelease` runs with an App token on a prerelease-only plan targeting a branch with `required_status_checks` and `merge_queue`
- **THEN** verctl enables auto-merge through `enablePullRequestAutoMerge` without squash fields and reports `auto_merge: enabled`

### Requirement: Prerelease auto-merge checks token and branch rules before writing

Before writing any file or pushing, a prerelease-only plan SHALL refuse `--auto-merge-prerelease` without `--pr` and refuse a token equal to `VERCTL_JOB_TOKEN`.
When the base branch lacks a `required_status_checks` ruleset, verctl SHALL skip auto-merge with a notice and leave the Version PR for manual merge.
With `merge_queue`, auto-merge SHALL omit squash fields; otherwise it SHALL use `SQUASH` with `<title> (#<number>)` and the pull request body.

#### Scenario: Job token refused before any write

- **WHEN** `verctl bump --pr --auto-merge-prerelease` runs on a prerelease-only plan with `VERCTL_JOB_TOKEN` equal to `GITHUB_TOKEN`
- **THEN** verctl exits non-zero before modifying any manifest, changelog, or fragment

#### Scenario: Missing ruleset skips auto-merge with a notice

- **WHEN** `verctl bump --pr --auto-merge-prerelease` runs with an App token on a prerelease-only plan and `main` has no `required_status_checks` ruleset
- **THEN** verctl opens or updates the Version PR without enabling auto-merge and reports a notice naming `required_status_checks`

### Requirement: Stable, promotion, and mixed Version PRs stay human-merged

`verctl bump --pr --auto-merge-prerelease` SHALL NOT enable auto-merge when the plan is empty or includes any non-prerelease target version.
When an open Version PR with auto-merge armed is updated to a non-prerelease or mixed plan, verctl SHALL call `disablePullRequestAutoMerge` and report `auto_merge: disabled` even when `--auto-merge-prerelease` is not set.
When `--auto-merge-prerelease` is not set on a prerelease-only plan, verctl SHALL leave any existing auto-merge state untouched.

#### Scenario: Updating an armed prerelease PR to stable disarms auto-merge

- **WHEN** an open Version PR has auto-merge enabled and `verctl bump --pr --promote --auto-merge-prerelease` updates it to a stable version
- **THEN** verctl calls `disablePullRequestAutoMerge` and reports `auto_merge: disabled`

#### Scenario: Mixed plan never arms auto-merge

- **WHEN** a bump plan moves one package to `0.2.0-rc.1` and another to `1.0.1`
- **THEN** verctl leaves auto-merge unset on the opened Version PR
