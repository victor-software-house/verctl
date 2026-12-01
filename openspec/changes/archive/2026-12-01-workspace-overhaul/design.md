# Design

## Context

This design implements [proposal.md](proposal.md) for [VER-108][ledger] on the `0.8.x-rc` pre-release train.
It aligns `verctl` with `ctl-core`'s virtual workspace layout, module-scoped naming discipline, and narrow public APIs.
It also creates clean homes for [VER-146][ledger] (release repair), [VER-143][ledger] (stale Version PR cleanup), [VER-096][ledger] (building blocks), and [VER-097][ledger] (Bun provider and npm client).

## Decisions

### 1. Six-crate virtual workspace isolating heavy dependencies

The repository becomes a virtual Cargo workspace (`resolver = "3"`) with six members sharing `[workspace.package]` version, edition, and `[workspace.lints]`:

```text
                verctl-core
               /     |     \
      verctl-git  verctl-github  verctl-registry
               \     |     /
               verctl-release
                     |
                  verctl
```

| Crate | Folder | Heavy dependencies isolated | Owns |
|:--|:--|:--|:--|
| `verctl-core` | `verctl-core/` | `ctl-core` (`input`, `input-json`), `garde`, `toml_edit`, `jsonc-parser`, `minijinja`, `semver`, `regex`, `glob`, `duct`, `os_pipe` | `config`, `bump`, `fragment`, `changelog`, `manifest` (`driver`, `gomod`, `marker`, `opt_out`, `lockfile`), `pins`, `runners`, `ci`, `stop`, `repo`, `lookup`, `env`, `process` |
| `verctl-git` | `verctl-git/` | `gix` | Git repository queries, history, tree reads, `files_named_at`, fetch, push, `detect`, `content` scratch helpers |
| `verctl-github` | `verctl-github/` | `octocrab`, `tokio` | GitHub REST client for PRs, Releases, drafts, assets, tags, branch rules, active runs, `$GITHUB_OUTPUT` |
| `verctl-registry` | `verctl-registry/` | `reqwest` | `crates_io` sparse index and API, custom `query`, `token`, `cooldown`, `http_date`, registry/trust check data models |
| `verctl-release` | `verctl-release/` | `sha2`, `tempfile` | `version` (prepare, apply, PR, content, pull_request, versions), `pending`, `gate`, `publish`, `publisher`, `bootstrap`, `trust`, `assets`, `packslip`, `semver`, `templates`, `check` |
| `verctl` | `verctl/` | `clap`, `ctl-core` (`app`, `completion`, `input-document`, `surface`, `usage`) | Binary entry point, `cli`, `presentation`, `instructions.md`, `operator_docs`, consolidated `tests/it/main.rs` |

Every crate-to-crate dependency is one-way:

1. `verctl-git`, `verctl-github`, and `verctl-registry` depend only on `verctl-core` and compile in parallel.
2. `verctl-git` and `verctl-github` no longer form a cycle because `Repo`, `Stop`, `Unavailable`, and secret env-var names live in `verctl-core`.
3. `cargo-deny` `bans.deny` adds `wrappers` so `gix` is only imported by `verctl-git`, `octocrab` and `tokio` only by `verctl-github`, and `clap` only by `verctl`.
4. `verctl-core` stays free of `gix`, `octocrab`, `tokio`, `reqwest`, and `clap`.
5. Each internal workspace dependency in root `Cargo.toml` uses `version = "={version}"` and a `pins` entry in `.ctl/ver.yaml`, matching `ctl-core`.

Alternative considered: keep a single crate with nested `src/<domain>/` modules.
It lost because `gix`, `octocrab`/`tokio`, and `reqwest` still recompiled inside one crate on every edit, cycles remained possible within one crate, and the operator promoted [VER-108][ledger] to land the workspace split while on `0.8.x-rc`.

Alternative considered: split into 10+ micro-crates (separate crates for `bump`, `fragment`, `changelog`, `packslip`, `assets`).
It lost because none of those carry an independent heavy dependency or external consumer, so extra crates would add crates.io bootstrap and manifest churn without build-time benefit.

### 2. Flat 5-variant `gate::Gate` replacing `Freeze` and `Stance`

`src/freeze.rs` moves to `verctl-release::gate` with `Freeze` and `Stance` replaced by one flat enum:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Gate {
    Open,
    Blocked { pending: Vec<PendingRelease> },
    Advisory { pending: Vec<PendingRelease> },
    Bypassed { pending: Vec<PendingRelease> },
    Unavailable { reason: String },
}
```

External contract changes:

1. `RegistryReport` serializes `"gate"` in place of `"freeze"`.
2. The bypass label is `verctl: bypass-gate` (`gate::BYPASS_LABEL`), replacing `verctl: unfreeze`.
3. `Tier` becomes `gate::Enforcement` (`MergeQueue`, `RulesetsWithoutQueue`, `Neither`, `Unknown { reason }`) serialized under `"enforcement"` in `status --format json`.
4. Automatic blocking on pull requests and merge groups keeps its public override (`--release-wait` / `VERCTL_RELEASE_WAIT`, default 1800s) and its explicit bypass path (the `verctl: bypass-gate` label on a pull request or merge group; `release` and `release --dry-run` omit the gate).

Alternative considered: flatten `Freeze` while keeping the `"freeze"` JSON key and `"verctl: unfreeze"` label.
It lost because the operator chose to retire the `freeze` label and JSON key cleanly while still on `0.8.x-rc`, making the gate vocabulary uniform across code, JSON, CLI messages, and GitHub labels.

### 3. Typed `CrateOrigin` replacing `RegistryRow.held` and `TrustRow.held`

`Crate.held: bool`, `RegistryRow.held: bool`, and `TrustRow.held: bool` are replaced by `Origin`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    DefaultBranch,
    PostTagMember,
    PullRequest,
}
```

1. `DefaultBranch`: crate exists on the default branch at or before the current tagged release (or standalone on the default branch); a 404 is `State::Missing`.
2. `PostTagMember`: crate exists on the default branch but was added to a Cargo workspace after the current version tag (Design A, [PR 460][pr-460]); a 404 is `State::New`.
3. `PullRequest`: crate exists only in the checked commit; a 404 is `State::New`.

`registry_check` splits into `check::registry` (`Report`, `Row`, `State`, `Evidence`, `Proof`, `ProofRow`, `Crate`, `Origin`) and `check::trust` (`Report`, `Row`, `State`), and `first_publish` folds into `trust` (`ApplyRow`, `ApplyState`).

Alternative considered: delete `held` from JSON with no replacement field.
It lost because callers inspecting `check registry --format json` benefit from knowing why an absent crate is `new` (pull request vs post-tag workspace member) without repeating git queries, and the operator selected a typed origin field.

### 4. Domain-noun naming and complete removal of `hold`, `held`, and `holds`

Every participle/invented-noun type and redundant module-prefix type is renamed:

| Old type | New location and type |
|:--|:--|
| `publish::{PublishPlan, PublishEntry, PublishOutcome, PublishLine, PublishRun}` | `publish::{Plan, Entry, Outcome, Row, Run}` |
| `publish::{Held, Allowed, Reads, Read, Stopped, Finished}` | `publish::{ReleaseHandle, Exemption, Context, Preparation, Failure, Completion}` |
| `freeze::{Freeze, Stance, Tier}` | `gate::{Gate, Enforcement}` |
| `github::{Found, Unpublished, Downloaded, ForgeRelease, PeeledTag}` | `github::{ExistingRelease, DraftState, AssetFile, ReleaseRecord, TagTarget}` |
| `pending::{Pending, PendingCommit, PendingPackage, PendingAsset, Asked, AtCommit}` | `pending::{Plan, Commit, Package, Asset, QueryContext, CommitBucket}` |
| `registry::{Added, Posted, Answer, Listing, RegistryCheck}` | `registry::{CreateOutcome, HttpOutcome, QueryReply, IndexStatus, Check}` |
| `registry_check::{RegistryReport, RegistryRow, RegistryState, TrustReport, TrustRow, TrustState}` | `check::registry::{Report, Row, State}` and `check::trust::{Report, Row, State}` |
| `versions::{VersionRow, VersionReport}` | `versions::{Row, Report}` |
| `semver_check::{SemverLine, Planned}` | `semver::{Row, Target}` |
| `release::{Recovered, Origins, OpenedPr}` | `version::{RecoveredFragment, FragmentOrigin, PrAction}` |
| `publisher::Appended` | `publisher::ExtraArgs` |
| `assets::Known` | `assets::DeclaredTargets` |
| `cli::{Valued, AfterVerb}` | `cli::{DefaultedOption, SubcommandOverrides}` |
| `content::Moved` | `content::FileDelta` |
| `opt_out::Denial` | `opt_out::Reason` |

Every remaining `hold`, `held`, and `holds` word in active Rust code, tests, docs, templates, `AGENTS.md`, `README.md`, and `.github/workflows/release.yml` is rewritten to direct verbs (`contain`, `store`, `have`, `keep`, `list`).
Historical `CHANGELOG.md` entries and `openspec/changes/archive/` records stay untouched.

Alternative considered: keep old names as deprecated type aliases.
It lost because `verctl` has no external Rust library consumers and the house rule forbids compatibility layers inside the `0.8.x-rc` train.

### 5. Single integration test binary and Copier workspace layout

1. `.copier-answers.yml` updates `layout: workspace` via `copier update --defaults --data layout=workspace`.
2. The 21 separate `[[test]]` entries in `Cargo.toml` consolidate into one integration test binary `verctl/tests/it/main.rs` with submodules, cutting link time across CI runners.
3. Public items not needed outside their crate become `pub(crate)`.
4. Future alignment: [VER-146][ledger] extends `verctl-release::gate`, [VER-143][ledger] extends `verctl-release::version`, [VER-096][ledger] introduces block traits in `verctl-core`, and [VER-097][ledger] adds `npm` beside `crates_io` in `verctl-registry`.

## Risks

1. Breaking JSON keys (`"gate"`, `"enforcement"`, `"origin"`) and label `"verctl: bypass-gate"` require consumers reading JSON or applying bypass labels to migrate when taking the next RC.
   Mitigation: ship a `patch!` changeset listing every JSON key, label, and library rename.
2. Splitting into six crates requires first-publish bootstrap on crates.io for the five new `verctl-*` crates.
   Mitigation: Design A ([PR 460][pr-460]) keeps `check registry` green until the next Version PR, after which `verctl release bootstrap` creates and registers trusted publishers for all five crates.
3. Moving files across crates touches imports in every test and doc example.
   Mitigation: execute in small, reviewable stacked PRs verified by CI on every step.

[ledger]: ../../../../tasks.yaml
[pr-460]: https://github.com/victor-software-house/verctl/pull/460
