---
verctl: patch
verctl:group: fixed
---

Read Cargo workspace members, inherited versions, targets, features, and `target_directory` in-process via `cargo_toml`, `glob`, and `cargo-config2` instead of shelling out to `cargo metadata`, so `verctl status`, `verctl check`, and `verctl version` work on virtual Cargo workspaces with no `cargo` binary installed.
