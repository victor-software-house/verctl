---
"verctl": patch
---

Accept any `2xx` status (including `202 Accepted`) on npm publish, trust, and OIDC writes, and treat duplicate `403 Forbidden` publish refusals as already published.
Send `npm-auth-type: web` only on interactive sessions, honor `publishConfig.tag`, fail fast when npm marks a version blocked or staged, and tighten feature flags in `Cargo.toml`.
