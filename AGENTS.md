# verctl

Stack-agnostic Version PR CLI.  
Fragments are Changesets YAML.  
Changelogs are minijinja (Jinja2); entries link their pull request and credit no maintainer.  
Ship the reusable workflow `.github/workflows/release.yml`, and `actions/version-pr`, `actions/publish`, and `actions/asset` for hand-written workflows.  
This repository releases through `.github/workflows/self-release.yml`.  
It calls the repository's own reusable workflow at the same commit, where `mise run ver` builds the verctl being released.  
`changelog.ts` is not used.

Operator contract: `verctl instructions` (installed with the binary) and `skills/verctl/SKILL.md` (operator skill, served from `.config/templates/SKILL.md.jinja`).  
This repo's queue is [`tasks.yaml`](tasks.yaml) (`VER-###`).  
Do not put operator invocation in this file.  
There is no repo-local `.agents/skills/`.

The `ver` task carries `ctl_core::mount_directives("ver")`: `raw`, `raw_args`, and the `#USAGE mount` line, so piped output stays what verctl wrote.  
Put it in `.config/templates/ver.jinja`.  
Do not copy it onto `tasks/ver/ver` while that file still pins a release that lacks `--usage-spec`.

Operator templates render a ctl-core `Surface` from `Cli`.  
The shared command inventory is the only verb list, and the shared invocation fragment owns the mounted examples and no-`--` rule.  
`operator_docs` byte-compares both renders with the committed skill and installed instructions; update them with `UPDATE_OPERATOR_DOCS=1 cargo test operator_docs`.

## Strings (do not regress)

Multiline Rust uses `indoc!`, `formatdoc!`, `writedoc!`, `printdoc!`, `eprintdoc!`, or `concatdoc!`.  
**No `concat!`.**  
**No escaped `\n` in a document.**  
A changelog, fragment, YAML, TOML, JSON, or any other fixture that is more than one line is an `indoc!` block.

```rust
// yes
indoc! {"
    # Changelog

    ## demo 1.0.1

    - Patch.
"}

// no
"## demo 1.0.1\n\n- Patch.\n"
```

Leave a raw `\n` only when that *is* the test:

- a single `'\n'` character;
- a fixture with carriage return line feed (CRLF) endings, `\r\n`;
- a one-line payload such as `"1.2.3\n"` or `tr -d '\n'`.

## Declared input is a schema

A repo writes its declarations in **`.config/ver.toml`** (or `.config/ver.yaml`, `.config/ver.yml`, `.config/ver.jsonc`, `.config/ver.json`) and its served-file templates in `.config/templates/`.  
`.config/` is shared with the other ctl CLIs (qctl reads `.config/q.*`, forkctl `.config/fork.*`), so nothing under it is verctl's by virtue of sitting there.  
`verctl.toml` is gone: not read, not tolerated.  
Every `path` in the file is relative to the directory containing `.config/`, which `config::root_of` derives.

A template in that tree must be tracked, and one the repo neither tracks nor ignores fails the run.  
Rendering nothing would leave the stale file served, and that is the failure served files exist to end.  
Ignored is disowned, a symlink is not followed, and outside the source tree was never ours to render.

A served mise task execs its tool from `PATH`: `mise where` reads the surrounding config, so it ignores the task's own `#MISE tools` pin.

`check` renders every template and rewrites every pin in memory at the versions the manifests contain, and fails on each file that differs.  
`render` writes the same bytes, so it is the one fix.  
A file that a template and a `pins` entry both claim is refused wherever templates render, before any write.

Anything a repo or a template declares is **one struct**, parsed once at the boundary and validated there.  
Code that uses a value never looks it up and converts it on the spot.

- `serde` parses shape and types.  
  `garde` validates the parsed value (`#[garde(custom(…))]`), so a complaint names its field.  
  Every schema is validated once, at its boundary (`Config::parse` for the file a repo writes, `Declared::parse` for what a template exports) and nothing downstream re-checks.  
  A rule that needs the rest of the document takes it as garde's context (`#[garde(context(Config as config))]`).
- Declarations a repo writes (`.config/ver.{toml,yaml,yml,jsonc,json}`, fragment frontmatter) are read through ctl-core's `input` feature: `Input` parses them strictly and places each problem on its line.  
  Do not add another parser here.
- Rules shared across schemas come from `ctl_core::validate`.  
  Each message names what a person has to change, such as "must declare at least one label" in place of "length is lower than 1".  
  Never ship a stock validator's wording.
- Every field states what it means when omitted, in its doc comment, and gets its default from `#[serde(default)]`.  
  A default that cannot be written as an attribute (one derived from a file name) is seeded before parsing, so the field stays non-optional.
- `Option` means a real third state, not "unset".  
  If a file is either executable or not, the field is `bool`.
- A thing several places share is **named once and listed by name** where it applies: `patterns.install`, then `patterns: [install]`.  
  It is never repeated, and never bound by where an entry happens to sit.  
  Names resolve once at the boundary; an unresolved name, a name listed twice, and a declaration nothing lists all fail the load.
- A setting that belongs to one tool is a typed option of that tool's
  publisher, read in the one place that names it (`CargoPublish::read`).
  It is never a field on every package, and never a piece of argv that
  verctl cannot check.
- Vocabulary that a bare number cannot express gets an enum with named variants (`Occurrences::{Once, Many, Never, Exactly, AtLeast}`), never a magic value.
- Facts about other tools are checked against their documentation, and the reference goes in the doc comment.  
  Git records only `0644`/`0755` for a regular file, so `executable` is the only mode a template may declare.

## Comments

Doc comments carry the why, on the item.  
Inline `//` prose inside a function body is litter: if a line needs explaining, name it better or lift it into the item's doc comment.

## Presentation

Command handlers return one serializable `Report`; they never print, select a view, or inspect the terminal.  
`presentation.rs` maps that model to ctl-core `Document`, `Fields`, and `Table` primitives through `Present`.  
ctl-core alone owns streams, color, width, wrapping, and table rendering.

Tests use an explicit width and `ColorMode::Never` for stable snapshots.  
JSON serializes the same report and never contains ANSI.  
Packages remain a table with the columns `name`, `version`, and `via`, instead of fields.

## Argv fixtures

One token per line.  
Flag+value stay together (`"--cwd", "packages/pkg"`).  
Do not glue `"bun", "publish", "--tolerate-republish"` onto one line.

## Flags and the environment

The root parser carries ctl-core's `env_prefix = "VERCTL"`, so every long option reads `VERCTL_<LONG>`.  
The actions set `env:` and run `exec verctl <verb>`; no action builds argv in bash, and no input restates a verctl default.  
Integration tests start the binary through `tests/common::verctl()`.  
It removes the colour variables and every `VERCTL_*` variable.  
A test that parses `Cli` directly runs `ctl_core::flags::env_under_flags` first, as `App` does.

## Process and mise

Run cargo, bun, and rustup through `process::run_inherit`.  
No `mise exec --`.  
Use mise tasks only.

## Release loop

Human writes `.changeset/*.md` only.  
**Write the fragment on the same PR that ships the behavior.**  
Do not save them up for a release dump.  
Never hand-edit versions or CHANGELOG.  
`version --pr` is the Version PR, and closes an open `verctl/release/<base>` pull request with a comment naming `HEAD` when no fragments remain pending.

`verctl check versions` compares each manifest to the merge-base of HEAD and the default branch.  
It exempts the Version PR in two places:

- locally, on a `verctl/release/<base>` branch;
- on GitHub, when the event's pull request comes from this repository's `verctl/release/<base>` branch for its current base, read through the API.

A version the default branch carries at its merge-base with HEAD is not a hand edit.  
On Actions the check fetches the base and default branches when the checkout lacks them or is shallow.  
CI does not skip.

Only the operator merges the Version PR.  
Nothing in CI merges it or enables auto-merge on it, so no release happens on its own.

### Template and tasks

The repository setup comes from the shared Copier template (project `rust-crate`, layout `workspace`), and `.copier-answers.yml` records its tag and answers.
The workspace has six published crates plus internal `crates/test-support`, sharing one `[workspace.package]` version and `[workspace.lints]`:

- `crates/core`: pure domain models, `.config/ver.{toml,yaml,yml,jsonc,json}` schema, manifest drivers, fragments, changelogs, lockfiles, pins, and subprocess runner (no git, GitHub, HTTP, or CLI deps).
- `crates/git`: all `gix` repository queries, history, tree reads, fetch, and push (`deny.toml` `wrappers = ["verctl-git"]`).
- `crates/github`: all `octocrab` and `tokio` GitHub REST API calls (`wrappers = ["verctl-github"]`).
- `crates/registry`: crates.io sparse-index and API client (`reqwest`, `crates-io`).
- `crates/release`: orchestration for versioning, content checks, release gate, pending plan, publishing, bootstrap, trust, assets, packslip, semver checks, and served templates.
- `crates/test-support`: unpublished workspace-only git repository fixture helpers shared across crate unit and integration tests.
- `crates/cli`: CLI binary (`clap` and `ctl-core`), presentation, facade re-exports, and one consolidated integration test binary (`crates/cli/tests/it/main.rs`).

Take a new tag with `copier update --defaults` and check `git diff --check` before committing.  
The shared `lint:workflow-policy` task (`mise_pins` rule) fails when a workflow names a mise version other than `min_version` in `mise.toml`.  
That includes the `mise-version` default of `release.yml`, which the template does not render.

`template.yml` calls the shared drift check of the public actions repository at the commit the template pins, reported as `template / Template`.  
It fails only a pull request that changes `.copier-answers.yml` without reaching the newest tag.  
A push to `main` or the daily run keeps a "Template update available" issue open while a newer tag would change a file.

`ci.yml` is rendered directly from the template with no local edit.
It calls the shared `rust-ci.yml` workflow with `build-scope`, `actions/mbx-cache` R2 per-object caching, `verify:static` on the light runner, and parallel `verify_tasks` shards (`verify:lint`, `verify:test`, `verify:doc`, `verify:features`) beside `Publish checks` (`semver` + `cargo package`) and `Release freeze`.
`missing_docs`, `missing_debug_implementations`, and the openssl and native-tls bans all apply as the template ships them.

`mise.toml` pins stable Rust through mr-boxington, whose remote object cache CI wires through `actions/mbx-cache`.
It also pins the dated nightly, for formatting and for `doc`, which builds rustdoc as docs.rs does.
That `doc` task is the docs.rs check, before the release; no release job waits for docs.rs.
`rust-toolchain.toml` and `rust-version` match.
`mise.toml` composes `verify` from the shards in `mise-tasks/verify.toml` and `.config/mise/conf.d/`.

`check:repo` comes from the template and runs every zero-compile task tagged `check` (TOML format, Markdown, spelling, prose, workflows, workflow policy, and OpenSpec).
Never edit `check:repo`.
This repo's other tasks live in `mise-tasks/`.

### CI and the release build

CI adds `deny:advisories`, `semver`, `cargo package`, and `check:registry` through the template's `rust-ci.yml`.
`.rumdl.toml` and `.typos.toml` carry local exceptions.
`mise.dev.toml` contains only the hook tools and arms the git hooks on `mise install`.
CI runs `MISE_ENV=ci`.

`self-release.yml` builds verctl once per platform in its `build` job.  
It calls `release.yml` with `verctl-artifact: verctl` and `MISE_ENV=ci,release`, so every release job runs that build.  
Each asset job packs that build with `release asset --prebuilt-self`, only for a target of the triple it was compiled for, which `build.rs` exports as `BUILD_TARGET`.  
The musl targets compile instead through the built-in `linux-x64-musl` and `linux-arm64-musl` recipes after `release.yml` sets up `actions/musl-tools`.  
`.config/packslip.toml` is the packslip manifest of the release, and the `publish` job signs the tarballs into `packslip.sigstore.json`.  
`mise.release.toml` is only a `ver` task that runs `verctl` from `PATH`, with no pin.  
Build verctl from source only there, never in every job.  
`.miserc.toml` defaults local `MISE_ENV` to `dev`.

verctl decides how many jobs there are; the workflow file decides where a fixed job runs.  
`ci` and `assets` exist because the number of verify checks or tarballs differs per repo.  
A workflow file is static, so it cannot list a number of jobs that is unknown when it is written.

The release workflow's fixed jobs run on its `runner` input.  
So do not add a `.config/ver.toml` runner key for them, and do not add a `release` runner section.  
Publishing a crate twice is wrong the same way two machines per tarball is wrong.

Generated Markdown surfaces (changelogs, Version PR bodies, GitHub Releases, and job summaries) render declaratively from compile-time typed Askama templates (`crates/core/templates/*.md.jinja`), never by assembling Markdown strings in Rust (operator, 2026-12-05).
Keep `minijinja` for runtime user overrides and `.config/templates/`.

### Release proofs

`version` rewrites `pins` onto the Version PR commit, because the tag names that commit and `release` pushes nothing.  
Actions run `verctl` from `PATH`.  
`release` creates a draft Release at HEAD with no tag, uploads the declared tarballs to it, publishes to the registries in config order, and then publishes the draft, which creates the tag.  
A failed upload leaves the draft and no tag.  
`status` then reports the release as partial, with the cause the run wrote into the draft, and a rerun skips every version a registry lists.  
`release` is exact-SHA plus a matching per-package CHANGELOG heading.

HEAD is the release reference: `release` releases every incomplete version HEAD's manifests contain, from HEAD, and a version HEAD's manifests do not contain stays unreleased.

Before any upload, `release` proves two facts about the commit:

- the default branch contains it;
- its `.github/workflows/` tree, taken at `GITHUB_SHA` when that names a commit and at HEAD otherwise, equals the one at the default tip.

Each has an `--allow-…` flag, and a run that uses one lists it under `allowed`.  
Cargo and bun are stock recipes, and nothing in the architecture is specific to them.  
Do not name private release skills in this repo.

A breaking library change (one `cargo semver-checks` fails as a patch) targets the `next` branch, which carries the next minor release.  
After each release from `main`, open a PR that merges `main` into `next` with a merge commit.  
That way `next` drops the consumed fragments and builds on the released version.

The version check accepts the versions that PR brings, because `main` carries them at its merge-base with HEAD.

### The release gate

`check registry` also fails while the default branch has a version whose release is incomplete, and names each pending `<name>@<version>`.  
It fails only when the Actions event is `pull_request`, `pull_request_target`, or `merge_group`, and then needs `GITHUB_TOKEN`.  
On any other event, and locally, the pending release is a notice.  
`release` and `release --dry-run` run `registry` without the gate.

The pending releases are the incomplete ones at HEAD whose version equals the one the merge-base with the default branch has.  
So a Version PR does not block itself on its own new versions.  
Before it decides, the check waits for a run of the `release_workflow` file at the default branch's tip, up to `--release-wait` seconds (`VERCTL_RELEASE_WAIT`, 1800 when omitted).

A pull request labelled `verctl: repair-release` passes the gate when every changed file is release/CI plumbing (no fragments, manifests, lockfiles, changelogs, or source files).  
A pull request labelled `verctl: bypass-gate` bypasses the gate, and no other `registry` proof.  
A pull request reads the label from the event payload, and a merge group reads it through the API from the pull request its head ref names.

`status` names the enforcement level from the default branch's rules (`gate::Enforcement`): `merge queue`, `rulesets without a queue`, or `neither`, where the gate is reported and not enforced.  
It shows the level as unknown, with the reason, without a token or when GitHub refuses the read, and never fails on it.

## Git

Conventional commits.  
lefthook runs the hooks.  
No `--no-verify`.  
Branch `type/number-desc`.  
The squash title is the PR title, and its body is the PR description.

## Changes

Plan a behaviour or contract change as an OpenSpec change in `openspec/changes/<name>/` before writing code.  
`openspec/config.yaml` contains this repository's context and rules, and `openspec validate <name>` checks the change.  
One change maps to one `tasks.yaml` row.
