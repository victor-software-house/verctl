# Proposal: Offline Cargo `NewCrate` parity contract test in CI

## Why

When `verctl-registry` builds `crates_io::NewCrate` from a `.crate` archive produced by `cargo package`, any future Cargo release could add or normalize a field differently from `verctl`'s manifest reader.
Because `verctl` pins its Rust/Cargo toolchain in `mise.toml`, an offline contract test that compares real `cargo publish` output against `verctl-registry` on every PR catches any Cargo drift automatically whenever the toolchain moves.

## What Changes

- Add an offline integration test in `verctl/tests/it/` that builds a rich multi-feature fixture crate (workspace inheritance, renamed `package =` deps, optional and `default-features = false` deps, target-specific deps, dev and build deps, features, badges, README, `rust-version`, `links`).
- Run the pinned `cargo publish --no-verify --allow-dirty` against a local `wiremock` sparse registry and capture the raw `<u32 le json_len><NewCrate JSON>` payload real Cargo transmits.
- Run `verctl_registry::publish::read_new_crate` on the `.crate` archive `cargo package` produces for the exact same fixture.
- Normalize dependency slice order and assert field-for-field JSON equality between Cargo's `NewCrate` and `verctl-registry`'s `NewCrate`.

## Capabilities

### New Capabilities

- `cargo-new-crate-parity`: Offline CI contract test proving `verctl-registry`'s `NewCrate` JSON matches the pinned `cargo publish` binary field-for-field.

## Impact

- `verctl/tests/it/`: new offline parity integration test module wired into `verctl/tests/it/main.rs`.
- Runs automatically in `verify:test` on every PR and toolchain update with zero external network access.
- Linked task: [`VER-163`](../../../../tasks.yaml).
