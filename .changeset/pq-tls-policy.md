---
"verctl": patch
---

Enforce strict post-quantum TLS 1.3 (`X25519MLKEM768` / `SECP256R1MLKEM768`) by default on verified PQ-capable hosts (`crates.io`, Sigstore, `raw.githubusercontent.com`) through a declarative host capability ledger (`crates/registry/src/http/tls/hosts.toml`).
Emit once-per-host `age`-style stderr warnings on classical TLS fallback for legacy hosts (`api.github.com`, `github.com`, `npm.pkg.github.com`, `registry.npmjs.org`), configurable via `VERCTL_PQC_REQUIRED`, `VERCTL_PQC_WARNINGS`, and `VERCTL_PQC_STRICT_HOSTS`, with a daily scheduled workflow that promotes upgraded hosts automatically.
