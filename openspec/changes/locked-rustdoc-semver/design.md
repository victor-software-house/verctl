# Design

## Context

`cargo-semver-checks` (v0.51.0) runs over 200 Trustfall semver lint queries against two rustdoc JSON files.
When invoked with `--baseline-version`, it builds empty placeholder `Cargo.toml` projects with no `Cargo.lock` for both the local crate and the registry baseline, running unlocked `cargo update` and `cargo metadata`.
When invoked with `--current-rustdoc <path> --baseline-rustdoc <path>`, it skips every Cargo invocation and network call and executes only the Trustfall diff in tens of milliseconds.

Every repository releasing through `verctl` tags each release using `config.tags.template` (such as `v0.9.0` or `{name}-v{version}`), so the baseline commit and its committed `Cargo.lock` are already in git.

## Goals / Non-Goals

**Goals:**

- Run `cargo doc --lib --no-deps` with `--locked` whenever `Cargo.lock` exists on both the current tree and the baseline tag tree.
- Share one target directory across all crates in the current tree and one per distinct baseline tag so workspace dependencies compile once and hit the build cache.
- Match `cargo-semver-checks`'s default heuristic feature selection and rustdoc JSON flags verbatim.
- Eliminate stderr scraping, crates.io owners queries, and `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` bypasses from `verctl semver`.
- Handle crate directory moves across releases by discovering each baseline crate's manifest by `[package].name` inside the extracted tag tree.

**Non-Goals:**

- Replacing `cargo-semver-checks`'s Trustfall lint engine or embedding its ~200-crate dependency graph into `verctl`.
- Changing `verctl release`'s deterministic sibling cooldown bypass in `verctl-release/src/publish.rs` when `cargo package` packages a locked workspace member right after a sibling upload.

## Decisions

### 1. Baseline source: release git tag materialized through `verctl-git`

For each checked crate with baseline version `V`, compute its release tag via `config.tags.render(V, Some(&package))`.
Add `verctl_git::extract_tag_tree(root, tag, dest, fetch) -> Result<PathBuf>`:

1. Look up `refs/tags/<tag>` locally and peel annotated tags to a commit tree.
2. When missing locally and `origin` exists, fetch `+refs/tags/<tag>:refs/tags/<tag>` through `gix` using `FetchDefault::from_env()` (shallow depth 1 when the local repo is shallow, `Shallow::NoChange` when full).
3. Write every regular file into `dest` preserving executable bits and skipping symlinks, returning the extracted subdirectory corresponding to `root`.
4. Fail with an explicit error naming `<tag>` when the tag exists neither locally nor on `origin`.

### 2. Rustdoc JSON build contract

For both current and extracted baseline trees, resolve Cargo configuration (`build.target`, `rustflags`, and `rustdocflags`) in-process via `cargo-config2` and workspace metadata via `verctl_core::members::workspace_metadata`, then build rustdoc JSON with:

- `RUSTC_BOOTSTRAP=1`
- `CARGO_ENCODED_RUSTFLAGS` extended with `--cap-lints=warn` and `-Awarnings`
- `CARGO_ENCODED_RUSTDOCFLAGS` extended with `-Z`, `unstable-options`, `--document-private-items`, `--document-hidden-items`, `--output-format=json`, and `--cap-lints=allow`
- `cargo doc --manifest-path <workspace-or-crate-manifest> --package <crate> --lib --no-deps --target-dir <shared-target-dir>`
- `--locked` whenever a `Cargo.lock` file exists at the workspace root containing that manifest
- `--features <csv>` containing all features declared in the crate's `[features]` table except exact names `default`, `unstable`, `nightly`, `bench`, `no_std` and prefixes `_`, `unstable-`, `unstable_` (matching `cargo-semver-checks`'s `FeaturesGroup::Heuristic`)

Read `[lib].name` (or `package.name.replace('-', "_")`) to locate `<target-dir>/[<build.target>/]doc/<lib_name>.json`.

### 3. Offline semver diff

Invoke `cargo semver-checks --current-rustdoc <current.json> --baseline-rustdoc <baseline.json> --package <name> --release-type minor`.
Passing `--package <name>` sets `ScopeMode::AllowList` so `cargo-semver-checks` prints the crate name instead of `<unknown>` while staying strictly offline.

### 4. Target directory lifecycle and semver compatibility

Baseline source trees extract into a `tempfile::TempDir` dropped at the end of `semver_check::run`.
Compiled target directories live under `<CARGO_TARGET_DIR or root/target>/verctl-semver/{current,baseline-<sanitized-tag>}` so incremental builds and remote object caches work across crates and runs.
`verctl_release::semver_check::run`'s public signature stays unchanged, and `verctl_core::cooldown::cooldown_rejections` remains exported for `0.9.x` semver compatibility while the unreleased `cooldown_rejected_versions` helper is removed.

## Risks / Trade-offs

- **Missing release tag:** A crates.io release without a matching git tag fails clearly naming the missing tag instead of silently falling back to unlocked resolution.
- **Crate moved between directories:** Discovering the baseline manifest by scanning member manifests inside the extracted tag tree handles directory reorganizations (including moving crates under `crates/`) without breaking baseline checks.
- **Custom `[package.metadata.cargo-semver-checks.lints]`:** File-mode `cargo-semver-checks` uses default lint levels rather than reading per-package metadata overrides; none of our repositories rely on per-package metadata overrides (removed in `0.4.7`).
