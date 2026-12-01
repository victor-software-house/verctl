# Split verctl into a multi-crate workspace and overhaul types and JSON contracts

## Motivation

`verctl` sits in one flat `src/` directory with 47 Rust files, 46 `pub mod` exports, and 21 separate integration test binaries.
Every build compiles `gix`, `octocrab`, `tokio`, `reqwest`, `minijinja`, and `clap` inside one crate, with module cycles between `git` and `github` and between `config` and its consumers.

Four naming and schema defects compound that sprawl:

1. Seventeen types use past participles or invented nouns (`Held`, `Stance`, `Found`, `Unpublished`, `Asked`, `Added`, `Allowed`, `Valued`, `Moved`, `Planned`, `Known`, `Recovered`, `Appended`, `Reads`, `Read`, `Stopped`, `Finished`).
2. Most types repeat their module name (`PublishPlan`, `PendingCommit`, `RegistryReport`, `VersionRow`, `SemverLine`).
3. `RegistryRow.held` and `TrustRow.held` are unread booleans that contradict Design A ([PR 460][pr-460]): a post-tag workspace member exists on `main` yet reports `state: "new"`.
4. `Freeze::Held { stance: Stance::Unfrozen | Stance::Reported, pending }` wraps unfrozen and advisory outcomes inside `Held`, and over 200 active lines still use `hold`, `held`, or `holds`.

Because `verctl` is still on `0.8.x-rc` with no external Rust library consumers, this change promotes [VER-108][ledger] to fix the workspace layout, types, and JSON contracts cleanly.

## Changes

1. **BREAKING** Split `verctl` into a 6-crate virtual Cargo workspace (`verctl-core`, `verctl-git`, `verctl-github`, `verctl-registry`, `verctl-release`, and `verctl`) with Copier `layout: workspace`, `cargo-deny` `wrappers`, and one consolidated `verctl/tests/it/main.rs` integration binary.
2. **BREAKING** Replace `freeze` with `gate`: flatten `Freeze` and drop `Stance` into a 5-variant `gate::Gate` (`Open`, `Blocked`, `Advisory`, `Bypassed`, `Unavailable`), rename JSON `"freeze"` to `"gate"`, rename `Tier` to `gate::Enforcement` (`"enforcement"`), and rename label `"verctl: unfreeze"` to `"verctl: bypass-gate"`.
3. **BREAKING** Replace `RegistryRow.held` and `TrustRow.held` with a typed `origin` enum (`default-branch`, `post-tag-member`, `pull-request`), split `registry_check` into `registry` and `trust` modules, and fold `first_publish` into `trust`.
4. **BREAKING** Rename all 17 participle/invented-noun types, drop redundant module prefixes, and remove every `hold`, `held`, and `holds` word from active code, tests, docs, and operator surfaces.

## Capabilities

### New Capabilities

- `workspace-layout`: six-crate workspace boundaries, `cargo-deny` `wrappers`, single integration test binary, and banned `hold`/`held`/`holds` vocabulary.
- `release-gate`: flat 5-variant release gate under `"gate"`, `"verctl: bypass-gate"` label, wait timeout, and `"enforcement"` level.

### Modified Capabilities

- `release-checks`: replace `held` boolean with typed `origin` enum (`default-branch`, `post-tag-member`, `pull-request`) in `registry` and `trust` JSON rows.

### Removed Capabilities

- `release-freeze`: retired and replaced by `release-gate`.

## Impact

1. Workspace manifests: root virtual `Cargo.toml`, six member manifests, `.copier-answers.yml`, `deny.toml`, and `.ctl/ver.yaml` internal dependency pins.
2. Consumers: callers taking the next RC rename `"verctl: unfreeze"` to `"verctl: bypass-gate"` and read `"gate"`, `"enforcement"`, and `"origin"` in JSON.
3. Operator surfaces: `.ctl/operator/instructions.md.jinja`, `.ctl/templates/SKILL.md.jinja`, `AGENTS.md`, `README.md`, and `docs/served-files.md`.
4. Releases: the five new `verctl-*` crates bootstrap on crates.io via `verctl release bootstrap` after the next Version PR (Design A, [PR 460][pr-460]).

[ledger]: ../../../../tasks.yaml
[pr-460]: https://github.com/victor-software-house/verctl/pull/460
