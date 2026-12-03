---
verctl: patch
---

Defer existing crates that enforce `trustpub_only = true` (and draft Release finalization) to OIDC CI during local `release --new` and `release bootstrap` runs without `VERCTL_TRUSTED_PUBLISHING_TOKEN`, so bootstrapping a new workspace member never attempts an API-token upload against already-protected crates.
