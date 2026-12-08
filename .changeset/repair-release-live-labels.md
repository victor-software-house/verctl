---
"verctl": patch!
---

Read pull request labels live from the GitHub API on `pull_request`, `pull_request_target`, and `merge_group` events in `ver check registry`.
Route every `GITHUB_EVENT_PATH` read through one shared `verctl_core::env::EventPayload` reader and replace `gate::Event::PullRequest { labels }` with `gate::Event::PullRequest { pull_request }`.
Downgrade missing default-branch crates awaiting bootstrap to `new` during `verctl: repair-release` repairs while keeping owner, `trustpub_only`, and `0.0.0` proofs enforced.
