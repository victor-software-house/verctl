---
verctl: patch
---

Add declarative `steps`, lifecycle attachment points (`at.version`, `at.verify`, `at.released`), declared `ecosystems`, and per-package `lockfile` and `publish` step overrides to `.ctl/ver.yaml`.
Enforce declared `writes` and parsed lockfile agreement on steps, verify workspace publish dependencies at load, refuse Cargo publish cycles, and publish Bun and Cargo packages in workspace dependency order.
