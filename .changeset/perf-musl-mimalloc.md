---
"verctl": patch
---

Use `mimalloc` as the global allocator on `cfg(target_env = "musl")` builds to avoid `mallocng` global lock contention in static Linux release binaries.
