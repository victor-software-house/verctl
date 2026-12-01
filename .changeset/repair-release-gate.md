---
verctl: patch!
---

Add `verctl: repair-release` (`gate::REPAIR_LABEL`) and `gate::Gate::Repairing` (`"state": "repairing"`) so release-plumbing repair pull requests (such as `verctl` pin bumps or workflow fixes) pass the release gate while package manifests, lockfiles, source files, and `.changeset/` fragments remain blocked.
