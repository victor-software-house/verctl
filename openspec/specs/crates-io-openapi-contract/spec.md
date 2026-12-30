# `crates-io-openapi-contract` Specification

## Purpose

Automated contract verification of `verctl-registry` REST paths, query parameters, request fields, and response shapes against crates.io's OpenAPI 3.1 schema.

## Requirements

### Requirement: `verctl-registry` REST expectations are validated against crates.io's OpenAPI 3.1 schema

The verifier SHALL check every path, query param, request field, and response field `verctl-registry` reads from crates.io's OpenAPI 3.1 schema.
It SHALL cover `GET /api/v1/crates/{name}` (`include`, `crate.trustpub_only`), `PATCH /api/v1/crates/{name}`, `GET /api/v1/crates/{name}/owners`, `GET /api/v1/crates/{name}/versions` (`per_page`, `sort`, `versions[]`, `meta`), `PUT /api/v1/crates/new`, `trusted_publishing/github_configs`, and `ApiErrorResponse`.

#### Scenario: Live crates.io OpenAPI check catches a removed field

- **WHEN** the contract verifier runs against an OpenAPI document missing `trustpub_data` on `GET /api/v1/crates/{name}/versions`
- **THEN** it exits non-zero naming the missing path and field

#### Scenario: Live crates.io OpenAPI check catches missing pagination parameters or metadata

- **WHEN** the contract verifier runs against an OpenAPI document missing `per_page`, `sort`, or `meta.next_page` on `GET /api/v1/crates/{name}/versions`
- **THEN** it exits non-zero naming each missing query parameter and metadata field

### Requirement: Direct crate publish response contract is verified against crates.io's OpenAPI 3.1 schema

The contract verifier SHALL verify that `PUT /api/v1/crates/new` defines a `200` JSON response exposing `crate` and `warnings` (`invalid_categories`, `invalid_badges`, and `other`).

#### Scenario: Missing field under `warnings` causes drift error

- **WHEN** the contract verifier runs against an OpenAPI document missing `warnings.invalid_categories` on `PUT /api/v1/crates/new`
- **THEN** it exits non-zero naming `PUT /api/v1/crates/new` and `warnings.invalid_categories`
