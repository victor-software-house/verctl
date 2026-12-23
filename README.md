# verctl

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/banner-dark.svg">
  <img src="docs/banner.svg" alt="verctl: Version PRs from Changesets-format fragments. Any stack.">
</picture>

Stack-agnostic version management, changelog generation, and release automation driven by Changesets-format `.changeset/*.md` fragments.
`verctl` ships the `ver` executable and is not `@changesets/cli`, Knope, or a `forkctl` verb.

```sh
ver init
ver status
ver check
ver check versions
ver check registry
ver bump
ver bump --pr
ver release
```

## Quick onboarding

Adopt `verctl` into an existing repository without preinstalling it:

```sh
mise x packslip:victor-software-house/verctl@latest -- ver init
```

`ver init` inspects existing manifests (`Cargo.toml`, `package.json`, `pnpm-workspace.yaml`, `pyproject.toml`, `go.mod`, `VERSION`) and `mise.toml`.
On an interactive terminal, it walks through a recommended-defaults fast path or custom setup.
It surgically merges the `verctl` pin into `mise.toml`, creates `.config/ver.{toml,yaml,jsonc}`, `.github/workflows/release.yml`, optional `.config/packslip.toml`, and `.changeset/README.md`, and prints repository-specific next steps.
For scripts and agents, run `ver init --yes` (or pass explicit flags / `--input FILE` with optional `--dry-run`, `--force`, and `--format json`).

## Install

Install signed release binaries through mise's `packslip:` backend (which also wires shell completions, `share/usage/ver.kdl`, and the `verctl` Agent Skill):

```toml
[tools]
"packslip:victor-software-house/verctl" = { version = "0.10.0-rc.5", lazy = true, lazy_bins = ["ver"] }
```

Or install from crates.io with `cargo install verctl`.
Run `ver skill` for the installed progressive Agent Skill, `ver skill <topic>` for topic deep dives, `ver skill --stub` for the portable `SKILL.md` stub, and `ver describe --json` for the machine-readable CLI schema.

## Output and input

Every command returns one typed report rendered consistently across terminal tables (`--format pretty`), tab-separated piped output (`tsv`), `csv`, `markdown`, and `--format json` (`--json`).
JSON output and parse errors never contain ANSI escape sequences regardless of `CLICOLOR_FORCE` or `FORCE_COLOR`, errors write only to stderr, and `--quiet` suppresses successful human output.

Every long flag also reads `VERCTL_<LONG>` from the environment (for example `VERCTL_CONFIG`, `VERCTL_DRY_RUN`, `VERCTL_FORMAT`), and every command accepts `--input FILE` (YAML or JSON, or `-` for stdin with `--input-format`).
CLI flags override environment variables, environment variables override `--input` documents, and documents override defaults.

## Configuration

Declare packages, drivers, publishers, runners, assets, pins, and hooks in `.config/ver.toml` (or `.config/ver.{yaml,yml,jsonc,json}`, discovered automatically when `-c` is omitted).
`.config/` is shared with `qctl` and `forkctl`; `verctl.toml` is not used.

Built-in manifest drivers cover `Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod` (`// vX.Y.Z`), `VERSION`, and `marker: true` (`# version: X.Y.Z`).
After writing manifest versions, `ver bump` refreshes workspace lockfiles (`Cargo.lock`, `bun.lock`, `package-lock.json`, `uv.lock`) and rewrites explicit workspace dependency requirements that a bump leaves out of range.

## Fragments and release candidates

Author one `.changeset/<slug>.md` fragment in the same pull request that ships the behaviour:

```md
---
my-crate: patch
"@scope/pkg": minor
---

Describe the change for the changelog.
```

Allowed bumps are `major`, `minor`, `patch`, `patch!` (intentional breaking patch that skips `ver semver` and files under `### Breaking`), `none`, and `promote`.
Optional `verctl:group` or `_:` metadata (`kind`, `scope`, `highlight`, `prerelease_only`, `supersedes`, `stable_summary`, `migration`) classifies entries under eight ordered headings (`Added`, `Changed`, `Performance`, `Fixed`, `Deprecated`, `Removed`, `Security`, `Breaking`).
An optional `.changeset/RELEASE_HEADER.md` adds an editorial release summary and is consumed with the Version PR.

New packages start at `0.0.0`, and their first fragment must be `patch` (`0.0.1`) unless the package sets `first_minor = true`.

To enter a prerelease train without editing `.config/ver.toml`, suffix a bump with `-<tag>` (such as `minor-rc` or `patch!-rc`) or run `ver bump --prerelease rc`.
Promote back to stable with `ver bump --promote --pr` or a `<package>: promote` fragment.
Static `prerelease = "<tag>"` in `.config/ver.toml` remains supported for permanent prerelease channels.

## Templates and generated Markdown

Built-in Markdown surfaces compile into the binary with [Askama](https://crates.io/crates/askama):

- Changelogs, Version PR bodies, GitHub Releases, and `$GITHUB_STEP_SUMMARY` live in [`crates/core/templates/`](crates/core/templates/) and support custom repository overrides via [minijinja](https://crates.io/crates/minijinja) (`changelog.template`, `proposal.template`, `release_notes.template`).
- `ver skill` and `ver describe` are served natively by `ctl-core` from [`crates/cli/src/skill.rs`](crates/cli/src/skill.rs) and Clap introspection, with zero Askama templates in the CLI crate; release tarballs pack the Tier 1 stub at `share/skills/verctl/SKILL.md` via `[[assets.generated]]` and `.config/packslip.toml`.
- Served repository templates live under `.config/templates/` and render via `ver render` / `ver bump` (checked by `ver check served`).

Entries link their pull request (from trailing `(#N)` in the first-parent commit subject) or commit SHA and credit external fork contributors outside `changelog.internal_authors`.

## Release workflow and registries

Repositories release through a thin caller of `.github/workflows/release.yml` (see [`examples/workflows/release.yml`](examples/workflows/release.yml)), or compose individual steps with [`actions/version-pr`](actions/version-pr/action.yml), [`actions/asset`](actions/asset/action.yml), [`actions/packslip`](actions/packslip/action.yml), and [`actions/publish`](actions/publish/action.yml).

1. `plan` runs `ver status --github-output` to plan incomplete releases at `HEAD`.
2. `assets` runs `ver release asset` per target (`darwin-arm64`, `linux-x64`, `linux-arm64`, `linux-x64-musl`, `linux-arm64-musl`, `windows-x64`, `windows-arm64`, `windows-x64-gnu`, custom archives, `zip`, `raw`, or macOS signed bundles/installers) and packs `[[assets.generated]]` files such as `share/usage/ver.kdl` and `share/skills/verctl/SKILL.md`.
3. `publish` signs `packslip.sigstore.json` (`ver release packslip`), uploads tarballs to a mutable draft Release at `HEAD`, publishes packages in dependency order, and publishes the draft last so the Git tag only appears after every upload succeeds.
4. `propose` runs `ver bump --pr`, authoring GitHub-Verified commits via GraphQL `createCommitOnBranch` (falling back to native Rust Smart HTTP `git-receive-pack` for symlinks or mode changes) without calling `git` or `gh`.

When `propose` runs with an App token, prerelease-only Version PRs enable GitHub auto-merge by default (`auto-merge-prerelease = true` in `release.yml`, `ver bump --pr --auto-merge-prerelease`, or `VERCTL_AUTO_MERGE_PRERELEASE`).
Stable and promotion Version PRs stay human-merged, and updating an armed prerelease PR to a stable or mixed bump disarms auto-merge.

- **crates.io:** CI uses OIDC trusted publishing automatically (`crates-io-trusted-publishing = true`) and refuses static registry tokens.
  Missing crates are staged into the draft Release (`VERCTL_STAGE_MISSING=true`) until `ver release bootstrap` creates them locally, registers trusted publishing, and enforces `trustpub_only = true`.
- **npm-family registries:** `bun`, `pnpm`, `npm`, and `yarn` pack `.tgz` tarballs and upload through `verctl-registry`'s HTTP client with keyless Sigstore SLSA provenance on public npm OIDC, plus interactive `ver release bootstrap` / `ver release trust`.
- **Release-only packages:** set `publisher = "none"` (or `publish = false` in `Cargo.toml` / `"private": true` in `package.json`) to publish GitHub Releases and tarballs with no registry upload.

## Checks and release gate

`ver check [CHECK]...` runs offline checks (`fragments`, `served`) by default, or any combination of `fragments`, `served`, `versions`, `registry`, `trust` (`--all` runs all five).

- `check versions` rejects hand-edited manifest versions outside the Version PR and replays the Version PR from its merge-base.
- `check registry` verifies crate existence, declared `owners`, and `trustpub_only`, and enforces the release gate on pull requests and merge groups so the default branch cannot advance past an incomplete release.
- `ver semver` builds locked rustdoc JSON for `HEAD` and the baseline release tag and runs `cargo semver-checks` offline for patch releases.

## Extension steps and hooks

Declare reusable argv or mise tasks under `[steps.<name>]`, attach them at `version`, `verify`, or `released` (`[at]` or `packages[].at`), or wire `publish.before` and `publish.after` hooks.
Steps receive `VERCTL_PLAN` (and package metadata for package-scoped steps) with GitHub and registry credentials stripped.

## License

MIT.
