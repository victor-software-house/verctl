# Design: crates.io OpenAPI 3.1 contract check

## Verified schema assertions

The contract checker reads the OpenAPI 3.1 JSON document and verifies the exact surface `verctl-registry` relies on:

1. `GET /api/v1/crates/{name}/owners`: exists, `200` schema exposes `users` items with `login` and `kind`.
2. `GET /api/v1/crates/{name}/versions`: exists, `200` schema exposes `versions` items with `num` and `trustpub_data`.
3. `GET /api/v1/trusted_publishing/github_configs`: exists, accepts `crate` query parameter, `200` schema exposes `github_configs` items with `id`, `repository_owner`, `repository_name`, `workflow_filename`, and `environment`.
4. `POST /api/v1/trusted_publishing/github_configs`: exists, request body `github_config` accepts `crate`, `repository_owner`, `repository_name`, `workflow_filename`, and `environment`.
5. `components.schemas.ApiErrorResponse`: exposes `errors` items with `detail`.

## Execution model

- PR CI runs the contract verifier offline against a checked-in minimal fixture (proving both pass and intentional drift failure) so PR builds never flake on external network outages.
- A weekly scheduled + `workflow_dispatch` GitHub Actions workflow fetches live `https://crates.io/api/openapi.json` (with `User-Agent: verctl-contract-check`), runs the exact same verifier, and fails loudly if crates.io drops or renames any relied-upon path, parameter, or property.
