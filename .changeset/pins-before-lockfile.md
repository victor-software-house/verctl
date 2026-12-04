---
verctl: patch
verctl:group: fixed
---

Rewrite `pins` before running lockfile owner commands and declared `version` steps so virtual Cargo workspaces pinning exact sibling requirements in `Cargo.toml` update `Cargo.lock` cleanly.
