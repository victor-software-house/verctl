---
verctl: patch
---

Eliminate duplicated logic and test setup across `verctl-github`, `verctl-release`, and `verctl`.
Modernize thread-local counter access in the allocation gate, replace `.unwrap()` with `?` in `verctl-registry` async test helpers, and clean up unnecessary rustdoc path qualifiers flagged by IntelliJ inspections.
