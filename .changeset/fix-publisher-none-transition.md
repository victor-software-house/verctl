---
verctl: patch
---

Treat crates from a tagged `publisher = "none"` or `marker = true` commit as new when a package turns on crates.io.
`ver status`, `ver release`, and `ver check registry` then leave the old tag closed and let the next Version PR pass.
