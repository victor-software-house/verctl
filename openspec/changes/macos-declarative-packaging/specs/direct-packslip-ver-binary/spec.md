# Direct packslip `ver` binary and environment notice

## Purpose

Define direct `packslip:` distribution of the `ver` binary (retiring served `tasks/ver/ver`) and the outside-`mise` notice.

## ADDED Requirements

### Requirement: Package ships the ver binary directly via packslip without a served mise task

The `verctl` crate SHALL ship its CLI executable named `ver` (keeping crate `verctl` and `VERCTL_*` environment variables) with `.config/packslip.toml` declaring `bin = ["ver"]`, shell completions, `share/usage/ver.kdl`, and `skills/verctl`.
The repository SHALL NOT serve `tasks/ver/ver` or `.config/templates/ver.jinja`.
`.github/workflows/release.yml` SHALL invoke `ver` directly rather than `mise run ver`.

#### Scenario: Consumer declares ver and packslip directly in mise.toml with lazy = true

- **WHEN** a consumer declares `"packslip:victor-software-house/verctl"` and `packslip` in `mise.toml` `[tools]` with `lazy = true` and `lazy_bins`
- **THEN** `mise lock --check` validates offline with zero remote `git::` clones, `mise install --locked` skips both tools, and invoking `ver` or `packslip` lazily installs only that tool strictly from `mise.lock`

### Requirement: Tool-invoking commands emit one notice when run outside mise

Tool-invoking commands (`release`, `release asset`, `release packslip`, `version`, `semver`) SHALL check for `__MISE_DIFF`, `__MISE_SESSION`, `MISE_SHELL`, `MISE_CONFIG_ROOT`, and `MISE_TASK_NAME`.
When none is set, `ver` SHALL emit one notice (stderr in pretty mode, `notices` in JSON, never corrupting JSON stdout) unless `VERCTL_NO_MISE_NOTICE=1` or `--no-mise-notice` is set.
When running inside `mise`, `ver` SHALL assume configured tools on `PATH` and emit no notice.

#### Scenario: Running ver release outside mise emits a single notice

- **WHEN** `ver release --dry-run` runs in a clean environment without any `MISE` activation variable
- **THEN** the report includes a notice stating `ver` is running outside `mise` and tool versions are not guaranteed, and `--format json` stdout remains valid ANSI-free JSON

#### Scenario: Running inside mise emits no notice

- **WHEN** `ver release --dry-run` runs with `MISE_TASK_NAME=release` or `__MISE_DIFF` set
- **THEN** no outside-`mise` notice is emitted
