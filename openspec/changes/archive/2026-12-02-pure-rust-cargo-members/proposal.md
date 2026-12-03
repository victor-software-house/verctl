# Pure-Rust Cargo workspace and metadata reader

## Why

`verctl_core::members` currently shells out to `cargo metadata --format-version 1 --no-deps --offline` whenever `verctl status`, `verctl check versions`, `verctl version`, `verctl release`, or `verctl semver` inspects a Cargo workspace.
That broke `Consumers` on every release since the 6-crate workspace split (`0.8.6-rc.18`, `0.8.6-rc.19`, `0.9.0`, and `0.9.1-rc.1`): lightweight runners that install only `verctl` and `jq` (without Rust or `mr-boxington`) fail when `verctl status --format json` tries to spawn `cargo`.

Everything `verctl_core::members` reads comes from static `Cargo.toml` files, directory globs, and Cargo configuration already readable in-process.

## What Changes

- Replace the `cargo metadata` subprocess in `verctl-core/src/members.rs` with an in-process Cargo workspace reader built on `cargo_toml` (`1.0.1`), `glob`, and `cargo-config2`.
- Resolve workspace roots, `[workspace].members` globs, `[workspace].exclude` patterns, implicit path-dependency members, `*.workspace = true` inheritance, `[workspace.dependencies]`, `[package].publish`, `[lib]`/`[[bin]]` targets, explicit and implicit optional-dependency features, and `target_directory` without spawning `cargo`.
- Add offline contract parity tests in `verctl/tests/it/cargo_parity.rs` comparing `verctl_core::members` field-for-field against real pinned `cargo metadata --format-version 1 --no-deps --offline` on both a multi-feature workspace fixture and `verctl`'s own workspace.
- Add an integration test running `verctl status --format json` on a virtual Cargo workspace with no `cargo` binary on `PATH`.

## Capabilities

### Modified Capabilities

- `workspace-publish`: Resolve Cargo workspace members, versions, targets, features, and target directories in-process with zero `cargo` binary requirement for planning, status, or checks.

## Impact

- `Cargo.toml`, `Cargo.lock`, `verctl-core/Cargo.toml`: add `cargo_toml = "1.0.1"` (zero new transitive crates) and expose workspace `cargo-config2` and `glob` to `verctl-core`.
- `verctl-core/src/members.rs`: pure-Rust workspace discovery, manifest inheritance, feature synthesis, target discovery, and `target_directory` resolution; zero `cargo` subprocess calls.
- `verctl/tests/it/cargo_parity.rs`: offline parity tests against real `cargo metadata` and a no-`cargo` `PATH` test for `verctl status`.
- Linked task: [`VER-169`](../../../../tasks.yaml).
