# Proposal

## Motivation

Adopting `verctl` in an existing repository currently requires copying three separate files by hand: `.config/ver.toml` from [examples/ver.yaml][examples-ver], the lazy tool entry in `mise.toml` from [examples/mise.toml][examples-mise], and the caller workflow in `.github/workflows/release.yml` from [examples/workflows/release.yml][examples-release].
Each manual step introduces drift between manifest paths, binary targets, lockfile hooks, and workflow permissions.

Evaluation against `mise 2026.12.5` shows that `mise` has no built-in multi-step select, multi-select, or conditional onboarding engine.
Its interactive primitives are limited to single-task `confirm`, per-machine single-line `[vars].prompt` saved in `$MISE_STATE_DIR/vars.toml`, `mise edit` for `mise.toml` alone, and `mise run --multi` for task picking.
Testing `mise x packslip:victor-software-house/verctl@0.10.0-rc.7 -- ver --version` in a clean directory without `ver` installed verified that `mise x` downloads and runs the signed `ver` binary directly in one command.

Queue row: [VER-182][ver-182].

## Changes

1. Add `ver init`, an interactive and scriptable brownfield onboarding command invocable without pre-installation via `mise x packslip:victor-software-house/verctl@latest -- ver init`.
2. Add read-only repository inspection (`verctl_release::init::inspect`) that resolves the git repository root and inspects existing Cargo, JavaScript/TypeScript, Python, Go, and `VERSION` manifests.
   It also identifies lockfile owners, binary targets, workspace pins, git remote metadata, and existing release tooling.
3. Add deterministic reconciliation and rendering (`verctl_release::init::plan` and `apply`) that generates minimal `.config/ver.{toml,yaml,jsonc}` validated through `Config::parse_as` and surgically merges `mise.toml` with `toml_edit`.
   It also writes `.github/workflows/release.yml`, optional `.config/packslip.toml` and `.changeset/README.md`, skips conflicting files unless `--force` or confirmed overwrite, and reports tailored next steps.
4. Build the interactive rail prompt flow on `ctl-core`'s `prompt` feature (`PromptSession`, `Form`, `Select`, `MultiSelect`, `Confirm`, `Input`, and embedded `Document` note cards).
   It offers fast-path recommended defaults plus conditional step-by-step customization with `Shift+Tab` back navigation, inline validation, native terminal cursor positioning, and full `--yes`, explicit-flag, `--dry-run`, `--input`, `VERCTL_*`, and ANSI-free `--format json` parity.
5. Update `ver instructions`, `ver skill`, [README.md][readme], and [AGENTS.md][agents] in the same change.

## Capabilities

### New Capabilities

- `interactive-init`: brownfield repository inspection, interactive and non-interactive reconciliation, surgical `mise.toml` updates, and verified onboarding via `ver init`.

### Modified Capabilities

None.

## Impact

1. Code: `crates/release/src/setup/init/` (`inspect`, `render`, `plan`), `crates/cli/src/cli/init.rs`, `crates/cli/src/commands/init.rs`, `crates/cli/src/presentation/init.rs`, and `crates/cli/build.rs`.
2. Dependencies: zero new third-party Cargo crates; enables `ctl-core`'s `prompt` feature and reuses workspace `toml_edit`, `ctl-core`, `verctl-core`, and `verctl-git`.
3. Docs and surfaces: [crates/cli/templates/instructions.md.jinja][tpl-instructions], [crates/cli/templates/SKILL.md.jinja][tpl-skill], [README.md][readme], and [AGENTS.md][agents].

[examples-ver]: ../../../examples/ver.yaml
[examples-mise]: ../../../examples/mise.toml
[examples-release]: ../../../examples/workflows/release.yml
[ver-182]: ../../../tasks.yaml
[readme]: ../../../README.md
[agents]: ../../../AGENTS.md
[tpl-instructions]: ../../../crates/cli/templates/instructions.md.jinja
[tpl-skill]: ../../../crates/cli/templates/SKILL.md.jinja
