---
verctl: patch
---

Package stock crates.io uploads once with `cargo package` and upload them directly through Cargo's transport-agnostic `crates-io` (`0.41.3`) crate over `reqwest` (`PUT /api/v1/crates/new`).
Read real HTTP `429` status codes, `Retry-After` headers, `Warnings`, and `cargo_compat` errors directly, reusing the packaged `.crate` archive on rate-limit retries without re-packaging.
