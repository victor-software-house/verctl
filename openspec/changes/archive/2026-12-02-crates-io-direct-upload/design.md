# Design: Direct crates.io upload via `cargo package` + `crates-io` 0.41.5

## Official `crates-io` crate with `reqwest` transport

`crates-io` `0.41.5` (from `rust-lang/cargo`) depends only on `http`, `percent-encoding`, `serde`, `serde_json`, `thiserror`, and `url`.
All six crates are already in `verctl`'s `Cargo.lock`, with zero `curl` or `openssl`.
Implementing `crates_io::HttpClient` over `verctl-registry`'s existing `reqwest` client gives us:

- Cargo's own `NewCrate`, `NewCrateDependency`, and `Warnings` types (updated automatically via Renovate so upstream schema changes surface at compile time).
- Exact `<u32 le json_len><json><u32 le tarball_len><tarball>` framing in `crates_io::Registry::publish`.
- Built-in `cargo_compat` handling (`200 OK` JSON `"errors"` decoded into `crates_io::Error::Api`).
- Full `headers: Vec<String>` on `crates_io::Error::Api { code, headers, errors }`, preserving the real `Retry-After` HTTP header that `cargo publish` discards.

## Packaging once and retrying without re-packaging

1. For stock crates.io uploads (`Check::CratesIo` with `["cargo", "publish", ...]` and a registry token), replace `"publish"` with `"package"` and run `cargo package` once (honoring `--locked`, `--no-verify`, and `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` for locked workspace siblings).
2. Resolve `<target_dir>/package/<name>-<version>.crate` via `cargo metadata --no-deps --format-version 1` (respecting `CARGO_TARGET_DIR`).
3. Extract normalized `Cargo.toml` and optional `README` from the `.crate` archive into `crates_io::NewCrate`, normalizing dependency requirements via `semver::VersionReq::parse`.
4. Call `verctl_registry::publish::crates_io_publish` inside the retry loop. On `PublishOutcome::RateLimited { retry_after, retry_at, detail }`, `release bootstrap` flushes trusted publishing, syncs `Bucket::sync_empty`, waits, and re-sends the already-built `.crate` file without re-running `cargo package`.

## `.crate` archive extraction choice (measured)

Measured on Ubuntu with Rust `1.100.0` under `verctl`'s exact `[profile.release]` (`opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`), 20 runs per archive:

| Method | Stripped binary | Added crates in `verctl` | 50 KiB `.crate` median / p95 | 2.3 MiB `.crate` median / p95 |
|:--|:--|:--|:--|:--|
| System `tar -xzf` + `TempDir` | 348.8 KiB | 0 | 957 µs / 1,103 µs | 2,596 µs / 3,606 µs |
| Pure-Rust `flate2` (`zlib-rs`) + `tar` | 365.6 KiB (+16.8 KiB standalone; `zlib-rs` already in `Cargo.lock`) | 2 (`flate2`, `tar`) | 7 µs / 34 µs | 7 µs / 36 µs |
| Pure-Rust `flate2` (`miniz_oxide`) + `tar` | 356.4 KiB (+7.7 KiB) | 6 | 56 µs / 84 µs | 57 µs / 95 µs |

Selected pure-Rust `flate2` (`zlib-rs`) + `tar`: 371x faster on 2.3 MiB archives, zero temp directories or subprocesses, and reuses `zlib-rs` already in `Cargo.lock`.

## Scope boundaries

- Applies to stock crates.io uploads with an environment token (CI OIDC, `release --new`, `release bootstrap`).
- Custom `publish: [...]` commands, non-crates.io registries, and tokenless local `~/.cargo/credentials.toml` runs keep subprocess execution.
- Parity against pinned `cargo publish` is verified in [`VER-163`](../2026-12-02-cargo-new-crate-parity/proposal.md).
