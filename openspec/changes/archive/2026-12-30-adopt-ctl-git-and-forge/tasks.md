# Tasks: Adopt `ctl-git` and `ctl-forge` in `verctl`

Queue row: [VER-201][tasks].
Depends on `ctl-core` releasing `ctl-git` and `ctl-forge` (`CTC-096`, shipped in `ctl-core 0.9.0-rc.12`).
Compile, format, lint, and test commands run on the build host.

## 1. Adopt `ctl-git` and delete duplicate push and remote code

- [x] 1.1 Bump `ctl-core` in [Cargo.toml][cargo-toml] to `=0.9.0-rc.12` (`CTC-096`) and enable `git-push`, `forge-blocking`, `forge-github-git`, `forge-github-repos`, `forge-github-pulls`, `forge-github-issues`, `forge-github-actions`, and `forge-github-graphql`.
  Verify: `cargo clippy --workspace --all-targets --locked -- -D warnings` passed on `ctc-096-forge`.
- [x] 1.2 Delete `crates/git/src/push.rs` and `crates/git/src/push/pack.rs` and wire `verctl_git::commit_branch_and_push` in [`crates/git/src/commit.rs`][verctl-commit] through `ctl_git::push_ref` (`Lease::Unconditional`) with `ctl-forge`'s GitHub `x-access-token` credential helper, keeping SSH/OpenPGP signing in `verctl-git`.
  Verify: `cargo nextest run -p verctl-git` passed all push, signing, and token-redaction tests on `ctc-096-forge`.
- [x] 1.3 Replace remote URL parsing/redaction in [`crates/core/src/runtime/repo.rs`][verctl-repo-rs] and token resolution in [`crates/core/src/runtime/env.rs`][verctl-env] with `ctl-git` and `ctl_forge::TokenResolver`.
  Verify: `cargo nextest run -p verctl-core` passed all URL parsing, `GITHUB_SERVER_URL`, and env precedence tests on `ctc-096-forge`.

## 2. Migrate `verctl-github` to `ctl-forge` and remove `octocrab`

- [x] 2.1 Migrate `pulls.rs`, `releases.rs`, `drafts.rs`, `release_state.rs`, `release_assets.rs`, `asset_upload.rs`, `actions.rs`, and `commits.rs` REST calls in [`crates/github/src`][verctl-github] onto `ctl-forge`'s `progeny`-generated GitHub `2026-03-10` client, preserving `lookup::Unavailable` error classification and `uploads.github.com` streaming asset uploads.
  Verify: `cargo nextest run -p verctl-github` passed all `wiremock` suites against `X-GitHub-Api-Version: 2026-03-10`.
- [x] 2.2 Migrate `createCommitOnBranch`, `enablePullRequestAutoMerge`, and `disablePullRequestAutoMerge` onto `ctl-forge`'s `cynic`-checked GraphQL client against `schema.docs.graphql`.
  Verify: `verctl-github` `commits` and `auto_merge` `wiremock` tests and CLI integration suites passed, including partial GraphQL error refusal and staging-ref cleanup.
- [x] 2.3 Remove `octocrab` from [Cargo.toml][cargo-toml] and [crates/github/Cargo.toml][github-cargo], allow `MPL-2.0` for `cynic` in [deny.toml][deny-toml], and drop obsolete `octocrab`-only skips (`base64 0.22`, `getrandom 0.2`, `sha2 0.10`, etc.).
  Verify: `cargo tree` shows zero `octocrab`, `cargo deny check licenses bans sources` passed, and Linux x86-64 release binary `.text` before/after is recorded in the PR body.

## 3. Operator surfaces and full verification

- [x] 3.1 Update `AGENTS.md`, `crates/cli/src/skill/topics.rs` (documenting `X-GitHub-Api-Version: 2026-03-10` and `VERCTL_GITHUB_TOKEN_CMD`), snapshots, and add `.changeset/adopt-ctl-git-and-forge.md`.
  Verify: all 1,889 nextest tests, `cargo clippy`, `cargo deny`, `mise run check:repo`, `mise run q check`, and `openspec validate adopt-ctl-git-and-forge --strict` passed.

[tasks]: ../../../../tasks.yaml
[cargo-toml]: ../../../../Cargo.toml
[deny-toml]: ../../../../deny.toml
[github-cargo]: ../../../../crates/github/Cargo.toml
[verctl-commit]: ../../../../crates/git/src/commit.rs
[verctl-repo-rs]: ../../../../crates/core/src/runtime/repo.rs
[verctl-env]: ../../../../crates/core/src/runtime/env.rs
[verctl-github]: ../../../../crates/github/src
