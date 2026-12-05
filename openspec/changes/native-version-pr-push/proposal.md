# Native Version PR Push

## Why

`crates/git/src/commit.rs` already constructs the Version PR tree and commit object in pure Rust with `gix`, including `.gitattributes` clean filters and unchanged-tree detection.
Only the final branch transfer shells out to the system `git push` binary, making `ver version --pr` the sole production code path that depends on an external `git` executable.
Commits pushed over `git push` also arrive unsigned on GitHub in CI runs that hold no private signing key, failing `require_signed_commits` rulesets.

## What Changes

1. **Path A: Pure-Rust Git Smart HTTP `git-receive-pack` and caller-key signing (`verctl-git`):**
   - Implement Git Smart HTTP v1 `git-receive-pack` (`GET /info/refs?service=git-receive-pack` + `POST /git-receive-pack`) and canonical PACK v2 encoding in `verctl-git` using workspace `reqwest` (`blocking`), `flate2` (`zlib-rs`), `base64`, and `gix`.
   - Remove the `git push` subprocess and credential-helper shell snippet from `crates/git/src/commit.rs`.
   - Support caller-key commit signing in `verctl-git` when `commit.gpgsign` is enabled in resolved git configuration (`gpg.format = ssh` via `gpg.ssh.program` / `ssh-keygen -Y sign`, and `gpg.format = openpgp` via `gpg.program` / `gpg`), embedding the armored `gpgsig` header into `gix::objs::Commit::extra_headers` before hashing and pushing.
   - Export filtered branch changes (`PreparedBranchCommit` and `BranchChange`) from `verctl-git` so forge adapters reuse `.gitattributes` clean filters and empty-tree checks.

2. **Path B: GitHub Verified commits via GraphQL `createCommitOnBranch` (`verctl-github` + `verctl-release`):**
   - Add `verctl_github::commit_on_branch` authoring commits through GitHub's GraphQL `createCommitOnBranch` mutation so GitHub automatically signs Version PR commits (`Verified`) for GitHub Apps, `GITHUB_TOKEN`, and personal access tokens.
   - Use a short-lived staging ref plus forced `PATCH /git/refs/heads/<branch>` swap and guaranteed staging-ref cleanup when updating an existing Version PR branch, preventing GitHub from auto-closing an open pull request.
   - Route `open_or_update_pr` to Path B whenever every added or modified entry is compatible with `FileAddition` (regular `100644` files, deletions, and updates to existing `100755` executables), and to Path A when creating a new `100755` executable or `120000` symlink.

## Capabilities

### New Capabilities

- `native-version-pr-push`: Pure-Rust Git Smart HTTP `git-receive-pack` with optional caller-key SSH/GPG signing in `verctl-git`, paired with GitHub GraphQL `createCommitOnBranch` Verified commits in `verctl-github` and `verctl-release`.

### Modified Capabilities

None.

## Impact

- `ver` no longer spawns `git` in production for any operation (`fetch`, `status`, `history`, `commit`, or `push`).
- Eligible GitHub Version PRs gain automatic GitHub Verified signatures with zero CI signing secrets.
- `verctl-git` remains generic and self-contained for any Git Smart HTTP server and supports caller-key SSH/GPG commit signing when configured.
