# Design: short forms for hand-typed flags

## Decisions

### Separate hand-typed flags from CI-only flags

Hand-typed flags get mnemonic short letters consistent across sibling commands (`-v` for `--vendored`, `-s` for `--skip-assets`, `-N` for `--new`, `-T` for `--allow-token-publish`), while workflow-plumbing flags driven via `VERCTL_*` stay long-only.

- Alternative considered: assign short letters to every flag in the CLI, including CI-only workflow flags.
- Why it lost: workflow flags like `--declared-assets` and `--release-wait` are set via `VERCTL_*` environment variables, and assigning them short letters exhausts mnemonic letters and increases collision risk on `release`.

### Use uppercase letters for `-N` and safety overrides

`--new` uses `-N` across both `status` and `release`, and the safety escape hatches use `-W` (`--allow-workflow-change`), `-B` (`--allow-off-default-branch`), and `-T` (`--allow-token-publish`).

- Alternative considered: use lowercase `-n` on `status --new` and `-N` only on `release --new`.
- Why it lost: `-n` already belongs to `--dry-run` through `ctl-core`'s `DryRunArgs`; reusing `-N` on both commands keeps `--new` uniform and avoids accidental dry-run confusion.

### Override and disable path

Every short flag aliases its long option and follows the existing precedence rule (command-line flag over `VERCTL_*` environment variable over input document over default).
