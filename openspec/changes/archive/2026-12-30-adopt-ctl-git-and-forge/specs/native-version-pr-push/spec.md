# `native-version-pr-push` Delta Specification

## MODIFIED Requirements

### Requirement: Pure-Rust Smart HTTP git-receive-pack push in verctl-git

`verctl_git::commit_branch_and_push` SHALL delegate Smart HTTP v1 (`GET /info/refs?service=git-receive-pack` and `POST /git-receive-pack`) PACK v2 pushes to `ctl_git::push_ref` (`Lease::Unconditional`) without spawning the `git` binary or carrying a duplicate `push.rs` implementation.
Credentials SHALL be sent only via HTTP Basic authentication (`x-access-token`) and SHALL never appear in error messages.

#### Scenario: New or updated branch pushes valid PACK v2 objects

- **WHEN** `verctl_git::commit_branch_and_push` pushes modified, added, executable, symlink, or deleted paths to an HTTP Git server
- **THEN** `ctl_git::push_ref` discovers remote refs via `GET /info/refs?service=git-receive-pack`, encodes only objects absent from the remote into a valid PACK v2 stream with SHA-1 trailer, posts `<old_oid> <new_oid> refs/heads/<branch>` with `report-status` and `side-band-64k`, and succeeds when the server reports `unpack ok` and `ok refs/heads/<branch>`

#### Scenario: Rejected push or auth failure never leaks the token

- **WHEN** the Git HTTP server responds with HTTP 401, band-3 fatal error, or `ng refs/heads/<branch> <reason>`
- **THEN** the push returns an error naming the failure reason and containing zero occurrences of the access token

### Requirement: GitHub Verified Version PR commits via GraphQL createCommitOnBranch

`verctl_github::commit_on_branch` SHALL author Version PR commits through `ctl-forge`'s `cynic`-validated GraphQL `createCommitOnBranch` mutation so GitHub signs them (`Verified`), using `ctl-forge` REST calls for staging ref lifecycle.
When updating an existing Version PR branch, it SHALL use a short-lived staging ref and forced ref swap without resetting the PR branch to its base.

#### Scenario: New Version PR branch receives a Verified commit

- **WHEN** `refs/heads/verctl/release/<base>` does not exist on GitHub
- **THEN** `commit_on_branch` creates the branch at `base_sha`, runs `createCommitOnBranch` via `ctl-forge` with base64-encoded additions and deleted paths, and returns the new commit OID

#### Scenario: Existing Version PR branch updates atomically without closing the PR

- **WHEN** `refs/heads/verctl/release/<base>` already exists on GitHub
- **THEN** `commit_on_branch` creates a temporary staging ref at `base_sha`, runs `createCommitOnBranch` on the staging ref, force-updates `refs/heads/verctl/release/<base>` to the signed commit OID, and deletes the staging ref on both success and failure
