---
verctl: patch
---

Pass `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` up front on the first and only `cargo publish` attempt for locked workspace members that depend on published workspace siblings, removing the failing-first-attempt stderr retry.
