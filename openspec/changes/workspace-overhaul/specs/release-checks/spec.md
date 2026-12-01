## ADDED Requirements

### Requirement: Registry and trust rows carry a typed `origin` field

Each row in `verctl check registry --format json` and `verctl check trust --format json` SHALL serialize `"origin"` as `default-branch`, `post-tag-member`, or `pull-request`, and SHALL NOT serialize a `"held"` boolean.

#### Scenario: Post-tag workspace member reports `post-tag-member` origin

- **WHEN** a workspace member crate `demo-extra` was added to `main` after tag `v0.1.0`, the gate is `open`, and `verctl check registry --format json` runs
- **THEN** the row for `demo-extra` serializes `"origin": "post-tag-member"` and `"state": "new"`, with no `"held"` key

#### Scenario: Crate added in a pull request reports `pull-request` origin

- **WHEN** crate `demo-new` exists only on the pull request branch and `verctl check registry --format json` runs
- **THEN** the row for `demo-new` serializes `"origin": "pull-request"` and `"state": "new"`, with no `"held"` key
