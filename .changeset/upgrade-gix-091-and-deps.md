---
verctl: patch
---

Upgrade `gix` to 0.91.0 with explicit minimal features (`attributes`, `auto-chain-error`, `pack-cache-lru-dynamic`) and switch `verctl-git` to `Repository::is_ancestor`, `is_ancestor_with_graph`, the discovery trust callback, and a 4 MiB object cache.
Upgrade workspace dependencies (`octocrab` 0.55.0 dropping `chrono`, `ctl-core` 0.8.0, `tokio` 1.54.1, `clap` 4.6.10, `jsonc-parser` 0.34.2, and patch updates) and remove the `RUSTSEC-2026-0543` advisory exception.
