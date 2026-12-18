---
verctl: minor
---

Add a built-in `windows-x64` asset target (`ubuntu-26.04`, `x86_64-pc-windows-gnu`, `.zip` default, and `{bin}.exe` stock binary path).
Provision the Linux MinGW-w64 cross toolchain automatically in `release.yml` via `actions/windows-tools`.
