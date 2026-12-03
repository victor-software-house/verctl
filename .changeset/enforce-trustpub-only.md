---
verctl: patch!
---

Enforce crates.io trusted-publishing-only (`trustpub_only = true`) by default in `check registry`, `check trust`, `release trust`, and `release bootstrap`, with `trusted_publishing_only: false` in `.ctl/ver.yaml` and `--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) as opt-outs.
