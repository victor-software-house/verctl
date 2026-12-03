# Tasks

## 1. Pure-Rust Cargo workspace reader in `verctl-core`

- [ ] 1.1 Add `cargo_toml = "1.0.1"` to workspace dependencies and wire `cargo_toml`, `cargo-config2`, and `glob` into `verctl-core/Cargo.toml`.
- [ ] 1.2 Implement pure-Rust workspace root discovery, member glob/exclude expansion, implicit path-dep discovery, workspace inheritance via `cargo_toml::Manifest::complete_from_path_and_workspace`, feature synthesis, target extraction, and `target_directory` resolution via `cargo-config2` in `verctl-core/src/members.rs`, removing the `cargo metadata` subprocess.

## 2. Parity and no-`cargo` tests

- [ ] 2.1 Add offline parity tests in `verctl/tests/it/cargo_parity.rs` comparing `verctl_core::members` against pinned `cargo metadata --format-version 1 --no-deps --offline` on a complex workspace fixture and on `verctl`'s own workspace.
- [ ] 2.2 Add an integration test running `verctl status --format json` on a virtual Cargo workspace with no `cargo` binary on `PATH`.

## 3. Release and `Consumers` proof

- [ ] 3.1 Add a patch `.changeset/` fragment, record `VER-169` in `tasks.yaml`, land on `main`, ship `0.9.1-rc.2`, and verify both `Self-release` and `Consumers` pass end to end.
