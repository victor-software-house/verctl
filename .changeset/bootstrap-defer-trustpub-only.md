---
verctl: patch!
---

Defer existing crates that enforce `trustpub_only = true` (and any workspace crates depending on them, plus draft Release finalization) to OIDC CI during local `release --new` and `release bootstrap` runs without `VERCTL_TRUSTED_PUBLISHING_TOKEN`, returning `Outcome::DeferredToOidc`.
