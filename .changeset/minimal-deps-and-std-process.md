---
verctl: patch
---

Unify TLS on `aws-lc-rs` by switching `octocrab` from `rustls-ring` to `rustls-aws-lc-rs`, drop unused `octocrab/tracing`, move `tokio/macros` to dev-dependencies, and set explicit minimal features across workspace dependencies.
Replace `duct`, `os_pipe`, and `regex` in `verctl-core` with `std::process::Command`, `std::io::pipe()`, and a deterministic ASCII version matcher in `pins`, removing `ring`, `regex`, `duct`, `os_pipe`, and three duplicate-version skips from `deny.toml`.
