# Rename `ver version` to `ver bump`

Queue row: `VER-186`

## Motivation

`ver version` is ambiguous: `version` is primarily a noun (and collides mentally with `--version`), rather than an action verb describing what the command does.
Renaming it to `ver bump` makes the subcommand an unambiguous verb matching prior art across version-management tools.

## Changes

1. Replace `Command::Version(VersionArgs)` with `Command::Bump(BumpArgs)` in `crates/cli/src/cli.rs` with zero backwards-compatibility alias or hidden subcommand.
2. Update `ver bump` invocations across `actions/version-pr/action.yml`, `.github/workflows/release.yml`, `.github/workflow-policy/verctl_policy.rego`, error diagnostics (`crates/release/src/checks/content.rs`), integration tests, and help snapshots.
3. Update operator templates and committed renders (`.config/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`, `.config/operator/instructions.md.jinja`, `crates/cli/src/instructions.md`), `README.md`, `AGENTS.md`, and `.config/ver.toml`.
4. Reject `ver version` with clap's unrecognized subcommand error (exit code 2), matching `prepare`, `pin`, `publish`, and `assets`.
