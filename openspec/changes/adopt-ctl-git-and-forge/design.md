# Design: Adopt `ctl-git` and `ctl-forge` in `verctl`

## Context

`verctl` is a multi-crate workspace (`verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, `verctl-cli`) that authors Version PRs, manages GitHub Releases and drafts, uploads release assets, and checks branch rulesets and workflow runs.
Once `ctl-core` ships `ctl-git` and `ctl-forge` (`CTC-096`), `verctl` can drop its duplicate Smart HTTP push, remote URL parser, token lookup, and `octocrab` dependency in favour of the shared crates.

## Decisions

### 1. Delegate Smart HTTP push in `verctl-git` to `ctl-git`, keep local Git logic in `verctl-git`

Replace `verctl-git/src/push.rs` and `verctl-git/src/push/pack.rs` with calls to `ctl_git::push_ref` passing `Lease::Unconditional` and `ctl-forge`'s GitHub `x-access-token` credential helper.
Keep `verctl-git`'s commit signing (`signing.rs`), working-tree status, merge-base, history, and branch-change classification (`is_github_graphql_eligible`) inside `verctl-git`.

- **Alternative considered:** Moving commit signing and `verctl`'s history/status queries into `ctl-git` now. No second CLI needs SSH/OpenPGP signing or release-history walks yet; moving only the shared transport layer keeps `ctl-git` minimal and avoids premature abstraction.
- **Override and disable path:** `verctl` continues to route eligible Version PR commits to GraphQL `createCommitOnBranch` and falls back to `ctl_git::push_ref` for new `100755` executables or `120000` symlinks; callers override the target host with `GITHUB_SERVER_URL`.

### 2. Migrate all `verctl-github` REST endpoints to `ctl-forge` (`2026-03-10`) and drop `octocrab` completely

Enable `ctl-core` features `forge-blocking`, `forge-github-git`, `forge-github-repos`, `forge-github-pulls`, `forge-github-issues`, and `forge-github-actions`.
Map each module in `verctl-github` onto the generated client and `ctl-forge`'s retry/rate-limit error classifier (preserving `lookup::Unavailable` semantics for 5xx, rate limits, and transport failures):

- `pulls.rs`: PR list/create/update/close/comment/author/labels (`forge-github-pulls`, `forge-github-issues`).
- `releases.rs`, `drafts.rs`, `release_state.rs`, `release_assets.rs`, `asset_upload.rs`: releases, drafts, tag refs, and asset uploads (`forge-github-repos`, plus raw `reqwest` stream upload to GitHub's `uploads.github.com` endpoint as today).
- `actions.rs`: active workflow runs (`forge-github-actions`) and branch rule types (`forge-github-repos`).
- `commits.rs`: staging ref create/force-update/delete (`forge-github-git`).

Remove `octocrab` completely in the same change so `verctl` carries one HTTP stack (`reqwest 0.13` + `rustls` + `aws-lc-rs`) and eliminates duplicate `base64 0.22` and `getrandom 0.2` versions.

- **Alternative considered:** Phasing migration so `verctl-github` keeps `octocrab` for releases/drafts while adopting `ctl-forge` only for PRs and refs. Keeping `octocrab` retains all its duplicate transitive crates and runs two GitHub clients side-by-side inside one binary.
- **Override and disable path:** `GITHUB_API_URL` continues to override the API base URL for GitHub Enterprise Server and `wiremock` integration tests; `GitHubConfig::api_version` allows overriding the default `2026-03-10` version header if an older GHES appliance requires `2022-11-28`.

### 3. Migrate `verctl-github` GraphQL mutations to `ctl-forge` (`cynic`)

Enable `forge-github-graphql` and rewrite `createCommitOnBranch` (`commits.rs`), `enablePullRequestAutoMerge`, and `disablePullRequestAutoMerge` (`pulls.rs`) as `cynic` `QueryFragment` / `InputObject` definitions validated at compile time against `schema.docs.graphql`.
Preserve partial-response error checks (`data` null or non-empty `errors` array fails closed) and staging-ref cleanup on failure.

- **Alternative considered:** Keeping hand-written GraphQL JSON strings over raw `reqwest`. That loses compile-time schema checking against `schema.docs.graphql` when GitHub changes input or payload types.
- **Override and disable path:** GraphQL mutations execute through the same `GITHUB_API_URL`-aware endpoint (`<api_base>/graphql`) so `wiremock` tests and GHES work identically.

### 4. Share `TokenResolver` and remote URL parsing without changing `verctl` CLI contracts

Delegate `GITHUB_TOKEN`/`GH_TOKEN` lookup to `ctl_forge::TokenResolver` and introduce the new optional `VERCTL_GITHUB_TOKEN_CMD` (unset by default, parsed via `shell-words` and executed directly without a shell, output redacted in errors, and stripped from child process environments alongside other credential variables).
Delegate `Repo`/`parse_remote`/`parse_slug`/`redact_userinfo` to `ctl-git`, preserving `verctl`'s `GITHUB_REPOSITORY` and `GITHUB_SERVER_URL` precedence rules in `verctl-github::repo_with`.

- **Alternative considered:** Keeping `verctl-core/src/runtime/repo.rs` beside `ctl-git`.
  That duplicates URL parsing and redaction bug fixes across two repositories.
- **Override and disable path:** `GITHUB_TOKEN`, `GH_TOKEN`, `GITHUB_REPOSITORY`, and `GITHUB_SERVER_URL` keep their existing precedence.
  Leaving `VERCTL_GITHUB_TOKEN_CMD` unset disables token-command execution.

## Risks and Trade-offs

- **GitHub `2026-03-10` breaking changes vs `2022-11-28`:** Before deleting `octocrab`, verify every `verctl-github` integration test fixture against the `2026-03-10` response shapes (especially releases, branch rules, and pull request endpoints).
- **Binary size delta:** Measure release `.text` size before and after removing `octocrab` and enabling `ctl-git` + `ctl-forge` on Linux x86-64; dropping `octocrab` + `base64 0.22` + `snafu` + `cargo_metadata` is expected to shrink or hold neutral release binary size under fat LTO.
- **Asset upload host (`uploads.github.com`):** Release asset uploads POST binary streams to the release's `upload_url` template on `uploads.github.com`, which sits outside `api.github.com`; keep the dedicated allowlisted stream uploader over `ctl-forge`'s redirect-free `reqwest::Client`.
