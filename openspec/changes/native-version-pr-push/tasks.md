# Tasks: Native Version PR Push

## 1. Path A: Pure-Rust Smart HTTP push and commit signing (`verctl-git`)

- [x] 1.1 Implement PACK v2 object collection and encoding in `crates/git/src/push/pack.rs` and verify emitted packs with `git unpack-objects --strict`.
- [x] 1.2 Implement Git Smart HTTP v1 `git-receive-pack` (`discover_refs`, pkt-line framing, `side-band-64k`, `report-status`, token redaction) in `crates/git/src/push.rs` and remove the `git push` subprocess from `crates/git/src/commit.rs`.
- [x] 1.3 Implement caller-key SSH and OpenPGP commit signing in `crates/git/src/signing.rs` honoring `commit.gpgsign`, `gpg.format`, `user.signingkey`, `gpg.ssh.program`, and `gpg.program`, plus unit tests.
- [x] 1.4 Export `PreparedBranchCommit`, `BranchChange`, and `EntryMode` (`is_github_graphql_eligible`) from `verctl-git` sharing `.gitattributes` clean filtering and empty-tree checks.

## 2. Path B: GitHub Verified commits and routing (`verctl-github`, `verctl-release`)

- [x] 2.1 Implement `verctl_github::commit_on_branch` using GraphQL `createCommitOnBranch` with staging-ref force-swap and cleanup on existing branches, covered by `wiremock` tests.
- [x] 2.2 Route `verctl_release::release::open_or_update_pr` to `verctl_github::commit_on_branch` for eligible changes and `verctl_git::commit_branch_and_push` for new `0755` executables, mode downgrades, or symlinks.
- [x] 2.3 Update operator docs, archive `VER-185` in `tasks.yaml`, and add a `.changeset/` fragment.
