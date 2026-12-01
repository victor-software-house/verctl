---
verctl: patch!
---

Split `verctl` into a six-crate virtual Cargo workspace (`verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, and `verctl`).

- Isolate heavy dependencies behind `cargo-deny` `wrappers`: `gix` in `verctl-git`, `octocrab` in `verctl-github`, `reqwest` in `verctl-github` and `verctl-registry`, and `clap` in `verctl`.
- Keep `verctl` as the CLI binary and facade crate re-exporting all workspace modules, and consolidate integration tests into one `it` binary (`verctl/tests/it/main.rs`).
- Update `templates::{plan, write, drift}` to take `surface: Option<&ctl_core::Surface>` so `verctl-release` stays free of `clap`.
- Update the Copier template to `v0.0.159` (`layout: workspace`) and move `mise` pins to `2026.11.16`.
