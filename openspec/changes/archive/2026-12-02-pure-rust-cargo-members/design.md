# Design

## Context

`verctl` runs on two kinds of CI runners:

1. Lightweight planning and consumer jobs (`Consumers` `Plan`, `release.yml` `Plan the release`, and `check` jobs) that install `verctl` without installing Rust, `cargo`, or `mr-boxington`.
2. Build and publish jobs (`Publish`, `Publish checks`, `Asset`) that run the target repository's pinned compiler toolchain.

Shelling out to `cargo metadata` inside `verctl_core::members` broke the first category of jobs on every virtual Cargo workspace.

## Goals / Non-Goals

**Goals:**

- Make `verctl_core::members::{members, versions, workspace_metadata}` 100% pure Rust with zero subprocess calls.
- Match `cargo metadata --format-version 1 --no-deps --offline` on workspace root discovery, member glob expansion, `exclude` filtering, implicit path-dependency members, `[workspace.package]` and `[workspace.dependencies]` inheritance, `[package].publish`, publish-ordering dependencies, `[lib]`/`[[bin]]` target names and kinds, implicit optional-dependency features, and `target_directory`.
- Guard against future Cargo manifest evolution with an offline parity contract test run on every PR and toolchain update.

**Non-Goals:**

- Removing `cargo package` (normalize/verify `.crate`) or `cargo doc --locked` (compile rustdoc JSON for `semver`), which genuinely depend on the target repository's pinned compiler toolchain.

## Decisions

### 1. Parse manifests with `cargo_toml` (`1.0.1`)

`cargo_toml` depends only on `semver`, `serde`, and `toml` (all already in `Cargo.lock`) and provides `Manifest::from_slice` plus `complete_from_path_and_workspace`, which resolves workspace inheritance and target auto-discovery (`src/lib.rs`, `autolib`, `src/main.rs`, `src/bin/*`).

### 2. Workspace root and member discovery

Given `manifest: &Path`:

1. Canonicalize `manifest` and parse it with `Manifest::from_slice`.
2. Determine the workspace root:
   - If the manifest has `[workspace]`, its directory is the workspace root.
   - Else if `[package].workspace` names a relative path, resolve that directory as the workspace root.
   - Else walk upward looking for an ancestor `Cargo.toml` declaring `[workspace]` that does not exclude this package directory and owns it (either via `members` globs, empty `members`, or a path dependency from another member).
   - Otherwise treat the manifest as a standalone single-crate workspace.
3. Expand `[workspace].members`:
   - If the root manifest also declares `[package]`, include the root directory first.
   - Expand glob patterns (`*`, `?`, `[`) relative to `workspace_root` in sorted order, keeping directories containing `Cargo.toml`; non-glob entries require `Cargo.toml` to exist.
   - Walk path dependencies pointing inside `workspace_root` that are not excluded and do not declare their own `[workspace]` (Cargo's implicit member rule).
   - Drop directories matching any `[workspace].exclude` entry (exact path, glob match, or directory prefix) and deduplicate preserving first-seen order.

### 3. Features, targets, dependencies, and `target_directory`

- **Features:** Start from explicit `[features]`, then synthesize implicit `<dep_key>: ["dep:<dep_key>"]` entries for every optional dependency across normal, build, dev, and `[target.*]` tables unless some explicit feature already references `dep:<dep_key>`.
- **Targets:** Emit `[lib]` when present (`proc-macro` if `proc_macro`, else explicit `crate_type` or `["lib"]`, name defaulting to `package.name.replace('-', "_")`) and `[[bin]]` targets (`["bin"]`).
- **Publish-ordering dependencies:** Collect dependencies across `[dependencies]`, `[build-dependencies]`, `[dev-dependencies]`, and `[target.<cfg>.*]`, using `detail.package` when renamed; a dev-dependency orders publishing only when it declares a `version`.
- **`target_directory`:** Resolve in-process through `cargo_config2::Config::load_with_cwd(&workspace_root)` (`build.target_dir`, which honors `CARGO_TARGET_DIR` and `.cargo/config.toml`), falling back to `workspace_root.join("target")`.

### 4. Parity contract and no-`cargo` test

Extend `verctl/tests/it/cargo_parity.rs` with:

- Parity tests asserting `verctl_core::members` matches pinned `cargo metadata --format-version 1 --no-deps --offline` on both a rich multi-member workspace fixture and `verctl`'s own workspace.
- An integration test running `verctl status --format json` on a virtual workspace with `PATH` containing no `cargo` binary.
