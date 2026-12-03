# Proposal: Automated crates.io OpenAPI 3.1 contract check

## Why

`verctl-registry` calls five crates.io JSON REST endpoints (`owners`, `versions`, `trusted_publishing/github_configs` list and create, and `ApiErrorResponse` parsing).
`rust-lang/crates.io` generates an official OpenAPI 3.1 document via `utoipa` at `https://crates.io/api/openapi.json`.
Checking our expected endpoint paths, query parameters, request bodies, and response fields against that live schema catches any upstream crates.io REST breaking change automatically before a real release hits it.

## What Changes

- Add an automated contract check script/task (and weekly/dispatch GitHub Actions workflow) that fetches `https://crates.io/api/openapi.json` (with a valid `User-Agent`) and validates every crates.io REST operation `verctl-registry` depends on:
  - `GET /api/v1/crates/{name}/owners` (`users[].login`, `users[].kind`)
  - `GET /api/v1/crates/{name}/versions` (`versions[].num`, `versions[].trustpub_data`)
  - `GET /api/v1/trusted_publishing/github_configs` (`crate` query param, `github_configs[]` fields)
  - `POST /api/v1/trusted_publishing/github_configs` (`github_config` request body fields)
  - `ApiErrorResponse` (`errors[].detail`)
- Keep PR CI offline by running the live OpenAPI fetch on schedule and manual `workflow_dispatch`, plus an offline unit test verifying the checker against a committed trimmed schema fixture.

## Capabilities

### New Capabilities

- `crates-io-openapi-contract`: Automated schema verification between `verctl-registry` REST calls and crates.io's published OpenAPI 3.1 specification.

## Impact

- New contract check task and scheduled/dispatch workflow in `.github/workflows/`.
- Offline test proving the contract check catches a missing or renamed field.
- Linked task: [`VER-164`](../../../../tasks.yaml).
