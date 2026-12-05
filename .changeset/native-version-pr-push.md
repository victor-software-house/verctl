---
verctl: patch
---

Author Version PR commits natively without invoking `git push`.

Eligible changes create GitHub-Verified commits through GraphQL `createCommitOnBranch` with a staging-ref force swap on existing branches.
Mode-changing executables and symlinks push over pure-Rust Git Smart HTTP `git-receive-pack` with optional caller-key SSH and OpenPGP signing.
