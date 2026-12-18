---
verctl: minor
---

Port `ver` to compile and run natively on Windows with zero new dependencies.
Add built-in `windows-x64` (`windows-2025`, MSVC), `windows-arm64` (`windows-11-arm`, MSVC), and opt-in `windows-x64-gnu` (`ubuntu-26.04`, MinGW-w64) asset targets with `.zip` and `{bin}.exe` defaults.
Use native `pwsh` on Windows legs in `release.yml` and `self-release.yml`, and provision Linux `-windows-gnu` cross builds via `actions/windows-tools`.
