---
verctl: patch
---

Rewrite explicit workspace dependency requirements in declared `Cargo.toml` and `package.json` manifests when a bumped package moves out of range.
Patch-bump the dependent, record `- Updated dependencies:` in its changelog, and accept those rewrites in `verctl check versions`.
