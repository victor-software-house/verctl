---
"verctl": patch!
---

An asset target may set `timeout_minutes`, from 1 to 80 and 15 by default.
It limits each `prepare`, `build`, `generated` command, and Xcode archive and export of that target.

An asset target may set `env`, variables that every command of that target receives, such as `DEVELOPER_DIR` to choose an Xcode.
The load refuses a malformed name and a credential variable.

`ver status --github-output` writes `job_timeout_minutes` on each `assets` row: four step limits plus 30, so 90 by default.
The `assets` job of `release.yml` reads it as its `timeout-minutes`, so a workflow that calls this `release.yml` needs this `ver` or newer.
