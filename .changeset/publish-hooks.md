---
verctl: patch
---

Add top-level `publish.before` and `publish.after` hooks to `.ctl/ver.yaml` that receive the resolved package list in `VERCTL_PUBLISH_PACKAGES` with credentials stripped.
