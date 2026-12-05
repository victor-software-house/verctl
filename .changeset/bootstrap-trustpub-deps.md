---
verctl: patch
---

Publish eligible existing crates.io prerequisites via OIDC during `ver release --stage-missing` so adding a new workspace crate that depends on an existing `trustpub_only` member completes bootstrap without deadlocking, and avoid requesting trusted publishing for deferred missing crates.
