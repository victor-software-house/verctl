# Tasks

The pull request's CI verifies every compile, format, lint, and test task.
This change is one part of [release-state-machine](../../release-state-machine/tasks.md).
That change records the operator's decisions in its section 0 and releases 0.8.0 in its section 5.
Tasks keep the numbers they had there.

State notes are from the code on `main` at [cb1be28][main], read on 2026-11-09 (UTC).

## 1. Blocks and built-ins

- [x] 1.2 Steps run as `mise run --raw` or argv with the `VERCTL_*` environment, `writes` enforced and `check` honoured.
  Declared ecosystems and per-package block overrides work.
  Proof: the building-blocks step scenarios pass.
  - Shipped in [steps schema and runner][pr535], [step lifecycle wiring][pr536], and the workspace publish graph change (`verctl_core::config::StepSpec`/`AttachPoints`/`EcosystemSpec`, `verctl_release::steps`, `crates/verctl/tests/it/steps.rs`, `crates/verctl/tests/it/building_blocks.rs`).
- [x] 1.3 verctl writes no lockfile; proof: `git grep` finds no write to a path ending in `.lock` in `src/`, and the lockfile ownership scenario passes
  - Verified: `verctl` invokes lockfile owners or declared Lockfile steps and checks parsed lockfile agreement (`steps::verify_lockfile_step` and `verctl_core::lockfile`).

[main]: https://github.com/victor-software-house/verctl/commit/cb1be28
[pr535]: https://github.com/victor-software-house/verctl/pull/535
[pr536]: https://github.com/victor-software-house/verctl/pull/536
