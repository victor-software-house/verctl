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

## `.crate` archive extraction choice

Before implementation, benchmark system `tar -xzf` against pure-Rust `flate2` (`zlib-rs`) plus `tar` in an ephemeral Linux box.
Measure stripped release binary size (`[profile.release]`), extraction latency on small (50 KiB) and large (2.3 MiB) `.crate` archives, and compile impact.
Record the measured numbers in the PR and tasks evidence.

## Scope boundaries

- Applies to stock crates.io uploads with an environment token (CI OIDC, `release --new`, `release bootstrap`).
- Custom `publish: [...]` commands, non-crates.io registries, and tokenless local `~/.cargo/credentials.toml` runs keep subprocess execution.
- Parity against pinned `cargo publish` is verified in [`VER-163`](../cargo-new-crate-parity/proposal.md).
