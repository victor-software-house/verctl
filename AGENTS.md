# verctl

Stack-agnostic Version PR and release CLI (`ver` binary, `verctl` workspace).
Fragments use Changesets YAML, built-in changelogs and release notes compile with Askama from `crates/core/templates/`, and custom repository overrides render with MiniJinja.
The repository backlog is [`tasks.yaml`](tasks.yaml) (`VER-###`), and behaviour or contract changes are planned under `openspec/changes/<name>/` (validated with `openspec validate <name>`, one change per `tasks.yaml` row).

## Workspace layout

The workspace has six published crates plus internal `crates/test-support`, sharing `[workspace.package]` and `[workspace.lints]`:

- `crates/core`: pure domain models, `.config/ver.{toml,yaml,yml,jsonc,json}` schema, manifest drivers, fragments, Askama release-note templates, lockfiles, pins, GitHub remote/token helpers via `ctl-core` (`ctl-git` / `ctl-forge`), and subprocess runner (no direct HTTP or CLI dependencies).
- `crates/git`: all `gix` repository queries, history, tree reads, fetch, commit signing, and Smart HTTP push via `ctl-core`'s `ctl-git` (`deny.toml` wrapper `verctl-git`).
- `crates/github`: all GitHub REST (`2026-03-10`) and `cynic`-checked GraphQL API calls via `ctl-core`'s `ctl-forge`, plus streaming asset upload/download (`deny.toml` wrapper `verctl-github`).
- `crates/registry`: crates.io and npm registry clients, sparse-index lookups, and OIDC provenance (`reqwest`, `crates-io`).
- `crates/release`: orchestration for versioning, content checks, release gate, pending plan, publishing, bootstrap, trust, assets, packslip, semver checks, served templates, and brownfield `init` reconciliation.
- `crates/test-support`: unpublished workspace-only git repository fixture helpers shared across unit and integration tests.
- `crates/cli`: CLI binary (`ver`), interactive `ver init` wizard on `ctl-core`'s `prompt` feature (`crates/cli/src/commands/init.rs`), presentation, facade re-exports, Askama-compiled `ver instructions` and `ver skill` (`crates/cli/src/docs.rs`), build-time release SHA capture (`crates/cli/build.rs`), and consolidated integration test binary (`crates/cli/tests/it/main.rs`).

## CLI instructions and skill

`ver instructions` and `ver skill` compile into the binary from Askama templates under `crates/cli/templates/` using `ctl-core`'s `CommandCatalog`.
Release tarballs generate `share/skills/verctl/SKILL.md` from `ver skill` via `[[assets.generated]]` in `.config/ver.toml` and expose it through `.config/packslip.toml`.
Keep no committed generated `instructions.md` or `SKILL.md`, no repo-local `.agents/skills/`, and no duplicate operator command reference in this file.

## Configuration and schemas

Repositories declare settings in `.config/ver.{toml,yaml,yml,jsonc,json}` and served-file templates in `.config/templates/`.
Because `.config/` is shared across ctl CLIs, nothing under it belongs to `verctl` by path alone; every `path` in config resolves relative to the directory containing `.config/` (`config::root_of`).
`verctl.toml` is retired and not read.

Every declared input (`.config/ver.*`, fragment frontmatter, template exports) parses once at its boundary through `ctl-core`'s `input` feature (`serde` for shape, `garde` for validation, `ctl_core::validate` for shared rules) into a typed struct with actionable error messages.
Downstream code consumes validated types without re-checking.

- Document each field's default when omitted and supply it via `#[serde(default)]` (seeding filename-derived defaults before parsing so fields stay non-optional).
- Use `Option` only for a real third state, never as "unset".
- Name shared items once and reference them by name (`patterns.install` -> `patterns: [install]`); unresolved, duplicate, or unused names fail at load.
- Keep tool-specific settings typed on that tool's publisher (`CargoPublish::read`), never as unvalidated argv or global package fields.
- Use named enums for domain vocabulary (`Occurrences::{Once, Many, Never, Exactly, AtLeast}`), never magic numbers.
- Check external tool facts against upstream documentation and cite them in doc comments (Git records only `0644`/`0755` for regular files, so `executable: bool` is the only template mode).

A served template in `.config/templates/` must be tracked in git; an untracked, non-ignored template fails the run, ignored files are skipped, and symlinks or out-of-tree targets are refused.
A file claimed by both a template and a `[[pins]]` entry fails before any write.
`ver check served` compares in-memory renders and pin rewrites against disk; `ver render` writes the exact same bytes.

## Coding, strings, comments, and presentation

Use `indoc!`, `formatdoc!`, `writedoc!`, `printdoc!`, `eprintdoc!`, or `concatdoc!` for multiline Rust strings; never use `concat!` or escaped `\n` in multiline fixtures (keep raw `\n` only for single-char `'\n'`, CRLF `\r\n` fixtures, or one-line payloads like `"1.2.3\n"`).
Put explanatory prose in item doc comments rather than inline `//` comments inside function bodies.
In argv test fixtures, place one token per line while keeping flag+value pairs together (`"--cwd", "packages/pkg"`).

Command handlers return one serializable `Report` and never print or inspect the terminal.
`presentation.rs` maps reports to `ctl-core` `Document`, `Fields`, and `Table` primitives via `Present`, keeping packages as a `name`/`version`/`via` table.
Snapshot tests pass an explicit width and `ColorMode::Never`; JSON serializes the same report with zero ANSI bytes.

The root parser sets `env_prefix = "VERCTL"`, binding every long option to `VERCTL_<LONG>`.
Actions and workflows set `env:` and execute bare `ver <verb>` directly without bash argv builders or `mise exec --`.
Integration tests launch the binary through `tests/common::verctl()`, which clears colour and `VERCTL_*` variables; unit tests parsing `Cli` directly call `ctl_core::flags::env_under_flags` first.
Run subprocesses (`cargo`, `bun`, `rustup`) through `process::run_inherit`, never `mise exec --`.

## Template, CI, and self-release

Repository configuration comes from the shared Copier template (`project: rust-crate`, `layout: workspace`, recorded in `.copier-answers.yml`).
Take new tags with `copier update --defaults`, verify `git diff --check`, and keep `.github/workflows/ci.yml` free of local edits.
`lint:workflow-policy` (`mise_pins`) enforces that every workflow's mise version matches `min_version` in `mise.toml`, including the `mise-version` default in `.github/workflows/release.yml`.

CI calls `victor-software-house/actions` `rust-ci.yml` with `build-scope`, `actions/mbx-cache`, `verify:static`, parallel `verify_tasks` shards (`verify:lint`, `verify:test`, `verify:doc`, `verify:features`), `Semver check`, `Package check`, `verify:coverage`, and `Release freeze`.
`mise.toml` pins stable Rust (matching `rust-toolchain.toml` and `rust-version`) through mr-boxington plus dated nightly for formatting and docs.rs rustdoc (`doc` checks docs.rs before release).
`check:repo` comes from the template and runs all zero-compile `check`-tagged tasks (never edit `check:repo`; repo tasks live in `mise-tasks/`).
`mise.dev.toml` arms lefthook on `mise install` (default local `MISE_ENV=dev` via `.miserc.toml`); CI runs `MISE_ENV=ci`.

`.github/workflows/self-release.yml` compiles `ver` once per platform (`ubuntu-26.04`, `ubuntu-26.04-arm`, `xcode-27`) and calls `.github/workflows/release.yml` at the same commit with `verctl-artifact: verctl` and `MISE_ENV=ci,release`.
Asset jobs pack that prebuilt binary via `ver release asset` (`VERCTL_PREBUILT_SELF=true`) when the target triple matches `BUILD_TARGET`, while musl targets build through the built-in musl recipes after `actions/musl-tools`.
`publish` signs `.config/packslip.toml` into `packslip.sigstore.json`.
Fixed jobs in `release.yml` run on its `runner` input; never add a `.config/ver.toml` runner key for fixed release jobs.

## Release loop, proofs, and gate

Write `.changeset/*.md` on the same PR that ships the behaviour, and never hand-edit versions or `CHANGELOG.md`.
`ver bump --pr` manages the Version PR (and closes an open `verctl/release/<base>` PR naming `HEAD` when no fragments remain); only a human merges the Version PR.

`ver check versions` compares manifests to the merge-base with the default branch, exempting only `verctl/release/<base>` locally or verified via the GitHub API on Actions (fetching missing or shallow history automatically).
Breaking library changes target the `next` branch, merging `main` back into `next` with a merge commit after each release from `main`.

`ver release` uses `HEAD` as the release reference.
Before uploading, it proves that the default branch contains `HEAD` and that `.github/workflows/` matches the default tip (each overridable via `--allow-*`, recorded under `allowed`).
It creates a draft GitHub Release with no tag, uploads declared tarballs, publishes registries in config order, and publishes the draft last to create the tag.

`ver check registry` enforces the release gate on `pull_request`, `pull_request_target`, and `merge_group` events (requiring `GITHUB_TOKEN`) whenever an incomplete release exists on the default branch matching the merge-base version.
It waits up to `--release-wait` seconds (default 1800) for an active `release_workflow` run and reads pull request labels live from the GitHub API.
`verctl: repair-release` passes the gate and downgrades missing default-branch crates awaiting bootstrap to `new` when only release/CI plumbing changed; `verctl: bypass-gate` bypasses only the gate.
`ver status` reports default-branch rule enforcement (`merge queue`, `rulesets without a queue`, `neither`, or unknown with reason) without failing on missing tokens.

## Git

Use Conventional Commits on `type/number-desc` branches with lefthook enabled (never `--no-verify`).
The PR title is the squash title and the PR description is its body.
