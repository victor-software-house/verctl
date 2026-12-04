---
verctl: patch
---

Allow `verctl release bootstrap` and `verctl release --new` to bootstrap `0.0.0` Cargo workspaces with no binary assets owed at `0.0.0`.
Classify crates as `Origin::PullRequest` in `check registry` and `check trust` when a pull request introduces `.ctl/ver.yaml` or enables publishing for existing crates.
