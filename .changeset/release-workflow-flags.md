---
verctl: patch!
---

Add the verctl options the reusable release workflow needs to run one command per step.
A global `--min-version <VERSION>` fails any command before it runs when verctl is older, in semver order.
`status --github-output` also writes `verctl-version`.
`status --mise-ignored-config-paths` (`VERCTL_MISE_IGNORED_CONFIG_PATHS`) checks the value and writes it as `mise-ignored-config-paths`.

`release asset --prebuilt-self` (`VERCTL_PREBUILT_SELF`) packs the running verctl for a target of the triple it was compiled for, and compiles every other target.
It replaces `--prebuilt` (`VERCTL_PREBUILT`) and `--prebuilt-triple` (`VERCTL_PREBUILT_TRIPLE`).
Both are removed, and only verctl's own release workflow used them.
