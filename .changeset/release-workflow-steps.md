---
verctl: patch!
---

The reusable release workflow drops the `mise-ignored-config-paths` input.
A caller that passes it drops it and keeps the tools only its own tasks need in a mise profile that `mise-env` leaves out, such as `mise.dev.toml`.
A tool that a `prepare.after` task needs stays in a profile `mise-env` loads, or is declared in that task's own `tools`.
More of its steps run one command each.

The `assets` and `publish` jobs run the plan's verctl through `mise exec`.
`verctl release --new` alone checks the `registry-token` secret, and no trusted-publishing token is minted when the secret is missing.
