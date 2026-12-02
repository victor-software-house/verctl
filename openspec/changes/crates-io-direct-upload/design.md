# Design: Direct crates.io upload via `cargo package` + `verctl-registry`

## Separation of concerns

`cargo package` already runs Cargo's full `prepare_for_publish` pipeline: workspace inheritance resolution, `Cargo.toml` normalization, `Cargo.toml.orig` preservation, path-to-version dependency rewriting, license and README inclusion, and optional build verification.
The resulting `target/package/<name>-<version>.crate` archive is a standard gzip-compressed tar archive containing the normalized `Cargo.toml` and packaged files.

Uploading that archive to crates.io (`rust-lang/cargo`, `crates/crates-io/lib.rs`, `Registry::publish`) uses one HTTP `PUT` to `<api>/crates/new`:

- Request headers: `Content-Type: application/octet-stream`, `Accept: application/json`, `Authorization: <token>`, `User-Agent: verctl/<version>`.
- Request body: `<u32 le json_len><utf-8 NewCrate JSON><u32 le tarball_len><.crate bytes>`.
- Response handling:
  - `200 OK`: parse `warnings` (`invalid_categories`, `invalid_badges`, `other`) and wait for sparse-index visibility as today.
  - `429 Too Many Requests`: read `Retry-After` header directly (HTTP-date or integer seconds per RFC 9110), fall back to JSON `errors[].detail` only for human context, and return `PublishOutcome::RateLimited { retry_at, retry_after, detail }`.
  - `400`/`409` with an already-published version detail: verify sparse-index listing and treat as `AlreadyPublished`.
  - Any other non-2xx: return structured `PublishOutcome::ApiError { status, details }`.

## Extracting `NewCrate` from the `.crate` archive

Read `<name>-<version>/Cargo.toml` (and the declared `readme` file, if present) straight from the packaged `.crate` archive:

- Every `[package]` metadata field (`name`, `version`, `authors`, `description`, `documentation`, `homepage`, `readme`, `keywords`, `categories`, `license`, `license-file`, `repository`, `links`, `rust-version`), `[badges]`, `[features]`, and `[dependencies]` / `[build-dependencies]` / `[dev-dependencies]` / `[target.*.dependencies]` is already normalized by `cargo package`.
- Map dependencies to Cargo's `NewCrateDependency` JSON schema (`name`, `version_req`, `features`, `optional`, `default_features`, `target`, `kind`, `registry`, `explicit_name_in_toml`, `artifact`, `bindep_target`, `lib`).
- Validate parity against `cargo`'s own `prepare_transmit` on a matrix of workspace members, renamed deps, target-specific deps, optional/default-feature deps, badges, and READMEs.

## Scope boundaries

- Applies to stock crates.io uploads (`Check::CratesIo`).
- Custom `publish: [...]` commands and non-crates.io registries keep subprocess execution.
- `verctl-registry` gains `flate2` + `tar` (or reuses existing workspace crates; check `Cargo.lock` before adding any crate).
- Must be verified end-to-end against `staging.crates.io` before cutting `0.9.1`.
