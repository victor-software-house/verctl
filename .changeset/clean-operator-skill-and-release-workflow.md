---
verctl: minor
---

Compile `ver instructions` and `ver skill` directly from typed Askama templates under `crates/cli/templates/` using `ctl-core`'s `surface-model` feature, delete committed generated `crates/cli/src/instructions.md` and `skills/verctl/SKILL.md` (plus `operator_docs` MiniJinja drift tests and `verctl_surface` runtime coupling), and ship `share/skills/verctl/SKILL.md` inside release tarballs via `[[assets.generated]]` and `.config/packslip.toml`.
Invoke bare `ver` directly across `.github/workflows/release.yml` and `mise-tasks/consumers/install.sh` with no `mise exec --`, no inline `sh -c` guards, no obsolete `crates-io` guard, and no hardcoded `MINIMUM` RC version floor.
