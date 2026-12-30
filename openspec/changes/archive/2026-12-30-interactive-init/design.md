# Design

## Context

`ver init` adopts `verctl` into an **existing repository** without pre-installing `ver`, without Copier templates, and without standalone shell scripts.
Unlike greenfield scaffolders such as `create-next-app`, `ver init` never creates application source code or package manifests.
It inspects the existing repository, reconciles release configuration against existing files, and leaves unrelated repository files untouched.

## Decisions

### 1. Invocation: `mise x` running `ver init`

Operators with only `mise` installed run:

```sh
mise x packslip:victor-software-house/verctl@latest -- ver init
```

- **Alternative considered:** implementing onboarding natively with `mise` built-in prompts (`tasks.<name>.confirm`, `[vars].prompt`, `mise edit`) or a Copier template.
- **Why it lost:** `mise 2026.12.5` provides no multi-step select, multi-select, conditional flow, or cross-file reconciliation; `[vars].prompt` saves per-machine strings in `$MISE_STATE_DIR/vars.toml` and leaks answers across repositories by variable name. Copier brings template-rendering UX and requires Copier installed.
- **Override and disable:** repositories with `ver` already installed run `ver init` directly.

### 2. Brownfield inspection and reconciliation

Underlying adoption logic draws from existing brownfield release and tooling commands:

- **Git root resolution** (from `cargo-dist init`): `inspect` resolves the covering git working tree root via `verctl_git::workdir_covering` (falling back to cwd when no `.git` directory exists) so `.config/`, `mise.toml`, and `.github/workflows/` never land inside a subdirectory.
- **Root-manifest package discovery** (aligned with [package-discovery][pkg-disc]): reads only root workspace and manifest files in fixed provider order (`Cargo.toml`, `pnpm-workspace.yaml` and `package.json`, `pyproject.toml`, `go.work` and `go.mod`, `VERSION`) without scanning arbitrary subdirectories. Polyglot repositories report each ecosystem's packages separately.
- **Minimal, self-validated config** (from `knope --generate` and `monochange`): emits only detected packages and non-default sections, then validates the rendered `.config/ver.<ext>` through `verctl_core::config::Config::parse_as` before writing any file.
- **Surgical updates and conflict safety** (from `cargo-dist init`, `shadcn init`, and `sentry-wizard`): existing `mise.toml` files are patched in place with `toml_edit` so comments, tasks, environment variables, and unrelated tools stay intact. Existing `.config/ver.*`, `.github/workflows/release.yml`, and `.config/packslip.toml` files are marked `unchanged` when identical and `skip` when they differ unless `--force` is passed or the operator confirms overwrite interactively. Competing release configs (`.changeset/config.json`, `release-plz.toml`, `knope.toml`, `dist-workspace.toml`) produce notices rather than silent overwrites.
- **Tailored next steps** (from `release-plz init`): reports concrete follow-up commands and settings URLs derived from detected packages, git remote `owner/repo`, and selected files (such as `mise lock`, GitHub App secrets, crates.io trusted publishing URLs, `ver release bootstrap`, and `ver check`).
- **Overrides and disable paths:** `--config-format`, `--publisher`, `--registry`, `--owners`, `--prerelease`, `--targets`, `--packslip` / `--no-packslip`, `--mise` / `--no-mise`, `--workflow` / `--no-workflow`, `--changeset` / `--no-changeset`, `--workflow-ref`, `--force`, and `--dry-run`.

### 3. Shared `ctl-core` interactive prompt engine

Interactive prompts run through `ctl-core`'s `prompt` feature (`PromptSession`, `Form`, `Select`, `MultiSelect`, `Confirm`, `Input`).
They share `ctl-core`'s `Theme`, `Document` (`Fields` and `Table`) note cards, `LiveRegion` native-cursor redraws, `Shift+Tab` back navigation, inline validation, and `ColorMode` / `BoxChars::Ascii` handling with zero `unsafe` code in `verctl`.
Interactive chrome writes to `stderr` so `stdout` remains clean for machine-readable output.

- **Alternative considered:** adding `cliclack`, `demand`, `inquire`, or `dialoguer` as a third-party dependency, or maintaining a local raw-mode prompt module inside `verctl`.
- **Why it lost:** external prompt crates pull conflicting terminal crates under `deny.toml` `multiple-versions = "deny"` and do not share `ctl-core`'s `Theme` or `Document` layout, while a local prompt engine duplicates rail/raw-mode maintenance across ctl CLIs. Building on `ctl-core`'s `prompt` feature gives every ctl CLI one shared, PTY-tested prompt chassis and deterministic `PromptSession::with_io` unit tests.
- **Override and disable:** passing `--yes` (`-y`) or any explicit configuration flag disables interactive prompting and resolves omitted options from detected defaults. Non-TTY execution without `--yes` or explicit flags fails fast with an actionable error instead of hanging on stdin. `--format json` suppresses interactive chrome and emits an ANSI-free `InitReport`.

### 4. Reusable workflow reference pinning

Generated `.github/workflows/release.yml` pins `victor-software-house/verctl/.github/workflows/release.yml@<ref>`.
`crates/cli/build.rs` embeds `VERCTL_BUILD_SHA` when `VERCTL_BUILD_SHA` or `GITHUB_SHA` contains a 40-character hex commit SHA during CI release builds, rendering `@<sha> # v<version>`.
Builds outside CI fall back to `@v<version>` with a comment advising a commit SHA pin.

- **Alternative considered:** querying the GitHub API during `ver init` to resolve tag SHAs online.
- **Why it lost:** local onboarding should stay fast, offline, and deterministic like `ver check` and `ver render`.
- **Override and disable:** `--workflow-ref <REF>` overrides the workflow ref explicitly; `--no-workflow` skips generating `.github/workflows/release.yml`.

## Risks and Trade-offs

- **Unix-only raw mode:** `termios` raw mode targets Unix platforms (`darwin`, `linux`), matching `ctl-term`'s supported platforms. Non-Unix builds compile cleanly and direct callers to pass `--yes` or explicit flags.
- **Single-pass Cargo workspace detection:** repositories with non-standard directory layouts outside root workspace declarations remain supported by editing the generated `.config/ver.toml` afterward.

[pkg-disc]: ../../package-discovery/proposal.md
