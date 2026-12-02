# Design: Live `staging.crates.io` smoke workflow

## Isolation from production

`https://staging.crates.io` runs the real `rust-lang/crates.io` server against an isolated staging database and sparse index (`https://index.staging.crates.io`).
The smoke workflow receives only `STAGING_CRATES_IO_TOKEN` (minted on `staging.crates.io`, never valid on production `crates.io`) and explicitly passes:

- `--crates-io-api https://staging.crates.io/api/v1`
- `--crates-io-index https://index.staging.crates.io`

## Exercised end-to-end path

1. Build `verctl` from `HEAD`.
2. Initialize a temporary fixture crate in runner scratch space with a unique version (`0.0.1-smoke.<run_id>`).
3. Run `verctl release --new --crates-io-api https://staging.crates.io/api/v1 --crates-io-index https://index.staging.crates.io` (proving `cargo package`, `crates-io` 0.41.5 `PUT /api/v1/crates/new`, `Warnings` parsing, and sparse-index wait on `index.staging.crates.io`).
4. Run `verctl release trust` and `verctl check trust` against `staging.crates.io` (proving `GET`/`POST /api/v1/trusted_publishing/github_configs`).
5. Fail clearly if `STAGING_CRATES_IO_TOKEN` is unset on manual dispatch, and skip cleanly if unset on scheduled runs.
