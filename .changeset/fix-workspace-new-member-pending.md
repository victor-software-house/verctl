---
verctl: patch
verctl:group: fixed
---

Ignore workspace member crates added after an already-tagged release commit when
checking whether that tagged release is still pending, so adding new crates to
an already-published workspace no longer blocks `propose` from opening the next
Version PR.
