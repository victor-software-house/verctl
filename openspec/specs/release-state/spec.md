# release-state Specification

## Purpose

How verctl derives release state from live git, GitHub, and registry facts on every run.

## Requirements

### Requirement: Release state is derived from facts on every run

verctl SHALL store no release state.
On every run it SHALL derive each package's stages from these facts:

- the fragments and the manifests
- the default branch's first-parent history and the lockfiles
- the registry and the remote tags
- the GitHub Release and its assets

It SHALL NOT read a label, a branch name, or an event payload to decide a
stage.

#### Scenario: A rerun on a later commit

- **WHEN** `demo@0.4.0` was published by an earlier run whose tag push failed, and two more commits have landed on `main` since without changing `Cargo.toml`
- **THEN** `verctl status --format json` reports `demo@0.4.0` as unreleased at HEAD
- **AND** `verctl release` run at HEAD publishes the draft, creates tag `v0.4.0` at HEAD, and reports the publish as `already`

#### Scenario: No label is read

- **WHEN** `GITHUB_EVENT_PATH` names a payload whose pull request carries no labels
- **THEN** `verctl status` and `verctl check` report the same result as with the label present

### Requirement: HEAD is the release commit

A release run SHALL release the versions HEAD's manifests contain, from HEAD (see `idempotent-publish`).
An existing tag that points to a commit HEAD contains, on or off the first-parent history, at the same version still satisfies completeness, so a finished release is never reopened.

#### Scenario: HEAD moved past an unreleased version commit

- **WHEN** commit `A` on `main` set `demo` to `0.4.0`, commit `B` followed without touching `Cargo.toml`, crates.io lacks `0.4.0`, and `verctl release` runs at `B`
- **THEN** it publishes, tags, and releases `demo@0.4.0` from `B`

#### Scenario: Existing tag at an earlier commit at the same version

- **WHEN** commit `A` set `demo` to `0.4.0`, tag `v0.4.0` points to `A` (a commit HEAD contains, on or off first-parent history) with `demo@0.4.0` on crates.io and its Release complete, and `verctl status --format json` runs at `B`
- **THEN** `verctl status --format json` reports no pending release for `demo@0.4.0`

### Requirement: Each transition is guarded and repeatable

verctl SHALL run a transition only when its guard holds.
It SHALL report `already` and do nothing when its postcondition already holds.
It SHALL stop the run at the first failed transition without attempting
anything that depends on it.

#### Scenario: The registry already lists the version

- **WHEN** crates.io's sparse index lists `demo` `0.4.0` and the tag is missing
- **THEN** `verctl release` does not run `cargo publish`
- **AND** it creates the tag and reports `publish: already`

#### Scenario: A dependency failed to publish

- **WHEN** `unixd` depends on `unixd-cache`, both move in one release, and `cargo publish -p unixd-cache` fails
- **THEN** `verctl release` exits non-zero and never runs `cargo publish -p unixd`

### Requirement: Publish precedes tag, and tags land on HEAD

verctl SHALL create a tag only after every publishing package the tag names is published (publishing the draft Release creates the tag at HEAD).
It SHALL treat an existing tag that peels to a commit at a different version, or a commit HEAD does not contain, as a conflict that stops the release.

#### Scenario: A tag on a commit at another version

- **WHEN** remote tag `v0.4.0` peels to a commit where `demo` is at `0.3.9` instead of `0.4.0`
- **THEN** `verctl release` exits non-zero before any side effect naming the tag and both commits

#### Scenario: A tag on a commit HEAD does not contain

- **WHEN** remote tag `v0.4.0` peels to an unrelated commit outside HEAD's ancestry
- **THEN** `verctl release` exits non-zero naming the tag and HEAD

#### Scenario: Two crates, two tags

- **WHEN** `tags` is `{name}-v{version}` and `unixd-cache@0.2.0` and `unixd@0.3.0` are published in one run
- **THEN** `verctl release` publishes drafts for `unixd-cache-v0.2.0` and `unixd-v0.3.0` at HEAD after both crates publish
