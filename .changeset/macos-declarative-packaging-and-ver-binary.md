---
verctl: patch
---

Add declarative Tier 2 (`bundle`) and Tier 3 (`xcode`) macOS packaging and verification under `assets.<id>.macos`.
Rename the shipped executable to `ver` (keeping crate `verctl` and `VERCTL_*` environment variables) and retire served `tasks/ver/ver` in favor of direct `packslip:` `[tools]` entries with `lazy = true`.
Emit one notice when tool-invoking commands run outside `mise`.
