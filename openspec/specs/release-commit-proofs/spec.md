# release-commit-proofs Specification

## Purpose

The checks a release run makes on its commit before any upload, tag or Release.
The commit is on the default branch, its workflows match that branch, and no earlier version is skipped.

## Requirements

### Requirement: The release commit is on the default branch

`verctl publish` SHALL refuse, before any publish, tag, or Release call, when
the release commit is not an ancestor of the default branch. It SHALL also
refuse when the check cannot run because there is no repository, no HEAD,
or no default-branch ref, and SHALL name which. `--allow-off-default-branch`
SHALL let the run continue.

#### Scenario: No default-branch ref

- **WHEN** the clone has no `origin/main`, `VERCTL_DEFAULT_BRANCH` is unset, and `verctl publish` runs
- **THEN** it exits non-zero, names the missing default-branch ref, and publishes nothing

#### Scenario: A commit off the default branch, allowed

- **WHEN** HEAD is not an ancestor of `origin/main` and `verctl publish --allow-off-default-branch` runs
- **THEN** it publishes, and the report lists `off-default-branch` under `allowed` with the two commits

### Requirement: The workflows of the run commit match the default branch

`verctl publish` SHALL refuse when the `.github/workflows/` tree of the run
commit differs from the tree at the default branch's tip. The run commit is
the one `GITHUB_SHA` names when that is a commit in the repository, and HEAD
otherwise, because Actions runs the workflows of `GITHUB_SHA`. It SHALL
refuse before any publish, tag, or Release call. `--allow-workflow-change`
SHALL let the run continue.

#### Scenario: A retry after a workflow change

- **WHEN** a version commit is retried after `.github/workflows/release.yml` changed on `main`, and `verctl publish` runs at that commit
- **THEN** it exits non-zero, names `.github/workflows/`, and publishes nothing

#### Scenario: A workflow change merged after the Version PR

- **WHEN** HEAD is the version commit, `GITHUB_SHA` names the newer tip of `main`, and `.github/workflows/release.yml` changed between them
- **THEN** the run commit's workflows match the tip, and the proof passes

#### Scenario: The same retry, allowed

- **WHEN** the same run passes `--allow-workflow-change`
- **THEN** it publishes, and the JSON report lists `workflow-change` under `allowed`

### Requirement: The workflow passes the allow flags through env

The reusable `release.yml` SHALL declare `allow-workflow-change` and
`allow-off-default-branch` as boolean inputs defaulting to `false`, and
SHALL pass them to verctl only through a step's `env:`.

#### Scenario: A caller allows a workflow change

- **WHEN** a caller passes `allow-workflow-change: true`
- **THEN** the publish step runs with `VERCTL_ALLOW_WORKFLOW_CHANGE=true` and no `run:` line contains the input
