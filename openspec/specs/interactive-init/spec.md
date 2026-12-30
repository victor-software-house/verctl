# interactive-init Specification

## Purpose

Interactive and non-interactive brownfield onboarding (`ver init`) that inspects repository manifests, reconciles `.config/ver.*`, `mise.toml`, `.github/workflows/release.yml`, and optional packslip files, and reports machine-readable results.

## Requirements

### Requirement: Repository Root Resolution

`ver init` SHALL resolve its target directory to the covering git repository root when run inside a git checkout, and to the current working directory otherwise.

#### Scenario: Running inside a nested crate directory

- **WHEN** an operator runs `ver init --yes` from `crates/app` inside a git repository
- **THEN** `.config/ver.toml`, `mise.toml`, and `.github/workflows/release.yml` are planned relative to the git repository root rather than `crates/app`

### Requirement: Root Manifest Inspection

`ver init` SHALL detect existing packages from root workspace and manifest files in fixed provider order (`Cargo.toml`, `pnpm-workspace.yaml` and `package.json`, `pyproject.toml`, `go.work` and `go.mod`, `VERSION`), together with lockfile owners, Cargo binary targets, git remote metadata, and competing release configs.

#### Scenario: Inspecting a Cargo binary workspace

- **WHEN** `ver init --yes --dry-run --format json` runs in a repository with a Cargo workspace containing a binary crate and `Cargo.lock`
- **THEN** the report detects the workspace package, its binary target, `cargo update --workspace` for `Cargo.lock`, and recommends release asset targets

#### Scenario: Detecting competing release tools

- **WHEN** `ver init --yes --dry-run --format json` runs in a repository containing `release-plz.toml` or `.changeset/config.json`
- **THEN** the report records a notice naming the detected existing tool without modifying or deleting its files

### Requirement: Validated Minimal Configuration

`ver init` SHALL render `.config/ver.toml` (or `.yaml` / `.jsonc` via `--config-format`) containing only detected packages and non-default settings, and SHALL validate the rendered text with `Config::parse_as` before writing any file.

#### Scenario: Generated configuration passes schema validation

- **WHEN** `ver init --yes --config-format toml` runs in a detected Cargo, npm, Python, Go, or `VERSION` repository
- **THEN** the written `.config/ver.toml` loads cleanly through `verctl_core::config::Config::load` and `ver check` passes on the repository

### Requirement: Surgical Mise Configuration Merge

When `mise.toml` already exists, `ver init` SHALL update only `[tools]` entries for `packslip:victor-software-house/verctl` (and `packslip` when packslip is enabled) using `toml_edit`, preserving existing comments, tasks, environment variables, and unrelated tools.

#### Scenario: Existing mise.toml preserves comments and tasks

- **WHEN** `ver init --yes` runs in a repository whose `mise.toml` already declares comments, `[env]`, `[tasks]`, and other `[tools]`
- **THEN** the updated `mise.toml` adds `"packslip:victor-software-house/verctl"` with `lazy = true` and `lazy_bins = ["ver"]` while keeping all existing comments, tasks, and tools intact

#### Scenario: Idempotent rerun leaves up-to-date mise.toml unchanged

- **WHEN** `ver init --yes` runs a second time after onboarding completes
- **THEN** `mise.toml`, `.config/ver.toml`, and `.github/workflows/release.yml` all report `unchanged` and no files are modified

### Requirement: Conflict Safety and Force Override

When `.config/ver.*`, `.github/workflows/release.yml`, or `.config/packslip.toml` already exists with differing content, non-interactive `ver init` SHALL mark the file `skip` unless `--force` is passed.

#### Scenario: Existing release workflow is preserved by default

- **WHEN** `.github/workflows/release.yml` already exists with custom content and `ver init --yes` runs without `--force`
- **THEN** the existing workflow is left untouched and reported as `skip`

#### Scenario: Force replaces conflicting generated files

- **WHEN** `ver init --yes --force` runs in a repository with a differing `.github/workflows/release.yml`
- **THEN** the workflow is replaced and reported as `overwrite`

### Requirement: Interactive Fast-Path and Customization

When stdin, stdout, and stderr are terminals, output format is pretty, and neither `--yes` nor explicit flags are passed, `ver init` SHALL present an interactive rail prompt on stderr.
The prompt SHALL offer recommended defaults or step-by-step customization and a confirmation step before writing files.

#### Scenario: Cancelling interactive prompts writes nothing

- **WHEN** an operator presses `Esc` or `Ctrl-C` during interactive prompts
- **THEN** terminal mode and cursor visibility are restored, no files are written, and the command reports cancellation cleanly

### Requirement: Non-Interactive and Machine Output Parity

`ver init` SHALL skip interactive prompts when `--yes` (`-y`) or any explicit configuration flag is provided, and SHALL fail fast on non-TTY stdin without them.
It SHALL write nothing under `--dry-run` and SHALL emit ANSI-free JSON under `--format json` regardless of `CLICOLOR_FORCE`.

#### Scenario: Non-TTY stdin without flags fails fast

- **WHEN** `ver init` runs with piped stdin and no `--yes` or configuration flags
- **THEN** the command exits non-zero with an actionable message recommending `--yes` or explicit flags

#### Scenario: JSON output under forced color contains no ANSI escapes

- **WHEN** `ver init --yes --dry-run --format json` runs with `CLICOLOR_FORCE=1`
- **THEN** stdout is valid JSON describing detected packages, planned files, and next steps with zero escape bytes

#### Scenario: Environment variables and input documents configure init

- **WHEN** `VERCTL_YES=true` is set or `--input init.yaml` supplies `yes: true` and `config_format: yaml`
- **THEN** `ver init` applies those options without prompting
