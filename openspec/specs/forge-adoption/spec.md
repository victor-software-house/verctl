# forge-adoption Specification

## Purpose

Adoption of `ctl-git` and `ctl-forge` (GitHub `2026-03-10` REST, `cynic` GraphQL, and safe `VERCTL_GITHUB_TOKEN_CMD` resolution) across `verctl` without `octocrab` or duplicate transport code.

## Requirements

### Requirement: `verctl` removes `octocrab` and duplicate transport code

`verctl` SHALL NOT depend on `octocrab` and SHALL NOT maintain local copies of `push.rs`, `push/pack.rs`, or remote URL parsing already shipped by `ctl-git` and `ctl-forge`.

#### Scenario: Dependency graph contains no octocrab

- **WHEN** `cargo tree` runs on the `verctl` workspace after adopting `ctl-core` (`CTC-096`)
- **THEN** `octocrab` is absent from `cargo tree` and `verctl-git/src/push.rs` does not exist

### Requirement: `verctl-github` uses `ctl-forge` GitHub `2026-03-10` REST and `cynic` GraphQL

Every REST call in `verctl-github` SHALL run through `ctl-forge`'s `progeny`-generated GitHub client sending `X-GitHub-Api-Version: 2026-03-10` by default and respecting `GITHUB_API_URL`.
Every GraphQL mutation (`createCommitOnBranch`, `enablePullRequestAutoMerge`, `disablePullRequestAutoMerge`) SHALL run through `ctl-forge`'s `cynic`-checked GraphQL client.
`verctl-github` SHALL preserve `lookup::Unavailable` classification for 5xx responses, rate limits, and transport errors.

#### Scenario: Version PR and auto-merge lifecycle via ctl-forge

- **WHEN** `verctl-github` lists, creates, updates, and arms auto-merge on a Version PR against a `wiremock` server
- **THEN** REST requests carry `Authorization: Bearer <token>` and `X-GitHub-Api-Version: 2026-03-10`, GraphQL mutations target `/graphql`, and 5xx or rate-limit responses still classify as `lookup::Unavailable`

#### Scenario: Missing token reports pre-filled setup URL

- **WHEN** `GITHUB_TOKEN`, `GH_TOKEN`, and `VERCTL_GITHUB_TOKEN_CMD` are unset during a GitHub operation
- **THEN** `verctl` fails closed with an error naming the env vars and containing a pre-filled `https://<host>/settings/tokens/new?` URL

### Requirement: Optional `VERCTL_GITHUB_TOKEN_CMD` runs safely and stays out of child processes

When `GITHUB_TOKEN` and `GH_TOKEN` are unset and `VERCTL_GITHUB_TOKEN_CMD` is set, `verctl` SHALL parse it via `shell-words` and run it directly without a shell.
`verctl` SHALL redact stdout and stderr of the token command in any error message and SHALL strip `VERCTL_GITHUB_TOKEN_CMD` from child process environments alongside `GITHUB_TOKEN` and `GH_TOKEN`.

#### Scenario: Child step cannot inherit `VERCTL_GITHUB_TOKEN_CMD`

- **WHEN** `VERCTL_GITHUB_TOKEN_CMD` is set in the environment and `verctl` spawns a configured step or asset command
- **THEN** the child process environment does not contain `VERCTL_GITHUB_TOKEN_CMD`

#### Scenario: Failing token command redacts secret output

- **WHEN** `VERCTL_GITHUB_TOKEN_CMD` exits non-zero after printing a token-bearing message on stderr
- **THEN** `verctl` returns an error without running a shell and with stdout and stderr redacted
