---
verctl: patch
verctl:group: fixed
---

Ignore workspace member crates added after an already-tagged release commit
when checking pending releases, and treat unbootstrappable workspace members on
a clear freeze as new notices so `propose` and the next Version PR stay
unblocked.
