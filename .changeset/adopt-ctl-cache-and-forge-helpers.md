---
verctl: patch
---

Use `ctl-core`'s bounded TTL cache for `VERCTL_GITHUB_TOKEN_CMD` (overridable via `VERCTL_GITHUB_TOKEN_CMD_TTL`), delegate GitHub REST error/ref and host-allowlist helpers to `ctl-forge`/`ctl-git`, and add `Display`/`From` conversions on `Repo`.
