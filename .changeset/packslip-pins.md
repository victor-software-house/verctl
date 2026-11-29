---
verctl: patch
---

Serve the `ver` task and `examples/mise.toml` with the `packslip:victor-software-house/verctl` tool, so mise reads the signed packslip, picks glibc or musl, links the skill and serves completions.
`verctl instructions` and the examples name the packslip backend for installing verctl.
The reusable release workflow installs verctl through the packslip backend and needs a caller whose served `ver` task is this release or later, so a caller that moves to this workflow pins `packslip:victor-software-house/verctl` and regenerates its lock.
