---
verctl: patch
_:
  kind: added
  scope: bump
---

Auto-refresh excluded nested `Cargo.lock` files (such as `bench/Cargo.lock`) that path-depend on bumped workspace crates during `ver bump`, and validate them in `ver check versions`.
