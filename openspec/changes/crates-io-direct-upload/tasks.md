# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Measure `.crate` extraction options

- [ ] 1.1 Benchmark system `tar -xzf` vs pure-Rust `flate2` (`zlib-rs`) + `tar` on stripped release binary size, compile impact, and extraction latency for 50 KiB and 2.3 MiB `.crate` archives in an ephemeral Linux environment.
  Verify: recorded numbers justify the selected extraction implementation.

## 2. `crates-io` 0.41.5 + `reqwest` adapter in `verctl-registry`

- [ ] 2.1 Add `crates-io = "0.41.5"` to `Cargo.toml` and `verctl-registry/Cargo.toml` and implement `crates_io::HttpClient` over `reqwest` plus `read_new_crate` and `crates_io_publish`.
  Verify: wiremock tests verify `200 OK` with warnings, `200 OK` `cargo_compat` errors, `429` with `Retry-After` HTTP-date and delta-seconds headers, already-published responses, and `401`/`503` errors.

## 3. Switch stock crates.io uploads in `verctl-release`

- [ ] 3.1 Package stock crates.io uploads once with `cargo package` and upload via `verctl_registry::publish::crates_io_publish`, feeding real `Retry-After` into `rate_limit::Bucket::sync_empty` and retrying without re-packaging.
  Verify: `verctl/tests/it/first_publish.rs` proves real `PUT /crates/new`, real HTTP `429` + `Retry-After` headers, and zero re-packaging on retry.
- [ ] 3.2 Update operator docs and add `.changeset/crates-io-direct-upload.md` (`patch`).
  Verify: PR CI `verify / Verify` passes all shards including `Publish checks` and `operator_docs`.
