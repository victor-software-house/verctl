# Proposal: Adopt `ctl-git` and `ctl-forge` and retire `octocrab`

Queue row: [VER-201][tasks].
Depends on `ctl-git` and `ctl-forge` from [ctl-core][ctl-core-repo] (`CTC-096`).

## Motivation

`verctl` currently owns three layers that belong in shared `ctl-core` leaf crates once `CTC-096` ships:

1. `verctl-git/src/push.rs` and `pack.rs` (replaced by [`crates/git/src/commit.rs`][verctl-commit]) carried 612 lines of pure-Rust Git Smart HTTP v1 `git-receive-pack` and PACK v2 logic that `forkctl` (`FRK-047`) also needs.
2. [`verctl-core/src/runtime/repo.rs`][verctl-repo-rs] and [`verctl-core/src/runtime/env.rs`][verctl-env] own remote URL parsing, redaction, and `GITHUB_TOKEN`/`GH_TOKEN` lookup duplicated across CLIs.
3. [`verctl-github`][verctl-github] depends on `octocrab 0.55`, yet 21 of its 32 API call sites (~66%) already bypass `octocrab`'s typed builders via raw `crab.get`/`crab.post`/`crab.patch`/`crab.graphql` with hand-written `serde` structs.
   `octocrab` also forces `cargo_metadata`, `snafu`, `arc-swap`, `secrecy`, and duplicate `base64 0.22` and `getrandom 0.2` versions into [Cargo.lock][cargo-lock].

Under `ctl-bundle-contract`, once `ctl-core` releases shared `ctl-git` and `ctl-forge` crates, `verctl` removes its own duplicates in the adoption PR.

## Changes

1. Bump `ctl-core` in [Cargo.toml][cargo-toml] to the release shipping `ctl-git` and `ctl-forge` (`CTC-096`), enabling `git-push`, `forge-blocking`, `forge-github-git`, `forge-github-repos`, `forge-github-pulls`, `forge-github-issues`, `forge-github-actions`, and `forge-github-graphql`.
2. Delete `verctl-git/src/push.rs` and `verctl-git/src/push/pack.rs`, delegating Smart HTTP v1 `git-receive-pack` pushes in [`crates/git/src/commit.rs`][verctl-commit] to `ctl_git::push_ref` (`Lease::Unconditional`) with `ctl-forge`'s GitHub `x-access-token` credential helper while keeping caller-key SSH/OpenPGP signing in `verctl-git`.
3. Replace [`verctl-core/src/runtime/repo.rs`][verctl-repo-rs] remote parsing/redaction and token resolution in [`verctl-core/src/runtime/env.rs`][verctl-env] with `ctl-git` and `ctl-forge`'s `TokenResolver`.
4. Migrate all REST operations in [`verctl-github`][verctl-github] (`pulls`, `releases`, `drafts`, `release_state`, `release_assets`, `asset_upload`, `actions`, `commits` refs) onto `ctl-forge`'s `progeny`-generated GitHub `2026-03-10` REST client (`X-GitHub-Api-Version: 2026-03-10`).
5. Migrate `verctl-github`'s GraphQL mutations (`createCommitOnBranch`, `enablePullRequestAutoMerge`, `disablePullRequestAutoMerge`) onto `ctl-forge`'s `cynic`-checked GraphQL client against `schema.docs.graphql`.
6. Remove `octocrab` from [Cargo.toml][cargo-toml], [crates/github/Cargo.toml][github-cargo], and [deny.toml][deny-toml] skips (`base64 0.22`, `getrandom 0.2`), keeping `MPL-2.0` allowed for `cynic`.

## Capabilities

### New Capabilities

- `forge-adoption`: Retires `octocrab` and duplicate Smart HTTP push and URL-parsing code by adopting `ctl-git` and `ctl-forge` (`2026-03-10` REST + `cynic` GraphQL).

### Modified Capabilities

- `native-version-pr-push`: Delegates Smart HTTP `git-receive-pack` push to `ctl-git` and `createCommitOnBranch` to `ctl-forge`'s `cynic` client without changing Version PR observable behaviour.

## Impact

- Removes `octocrab` and its duplicate transitive versions from `verctl`'s dependency graph and release binaries.
- Unifies Smart HTTP push, remote parsing, token resolution, and GitHub API `2026-03-10` contracts across `verctl` and `forkctl`.
- Keeps `verctl-git`'s caller-key SSH/OpenPGP signing, history/status/merge-base queries, and `verctl-release`'s capability routing unchanged.

[tasks]: ../../../../tasks.yaml
[cargo-toml]: ../../../../Cargo.toml
[cargo-lock]: ../../../../Cargo.lock
[deny-toml]: ../../../../deny.toml
[github-cargo]: ../../../../crates/github/Cargo.toml
[verctl-commit]: ../../../../crates/git/src/commit.rs
[verctl-repo-rs]: ../../../../crates/core/src/runtime/repo.rs
[verctl-env]: ../../../../crates/core/src/runtime/env.rs
[verctl-github]: ../../../../crates/github/src
[ctl-core-repo]: https://github.com/victor-software-house/ctl-core/pull/455
