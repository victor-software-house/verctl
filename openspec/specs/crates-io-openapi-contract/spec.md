# `crates-io-openapi-contract` Specification

## Purpose

Automated contract verification of `verctl-registry` REST paths, query parameters, request fields, and response shapes against crates.io's OpenAPI 3.1 schema.

## Requirements

### Requirement: `verctl-registry` REST expectations are validated against crates.io's OpenAPI 3.1 schema

The contract verifier SHALL validate that crates.io's OpenAPI 3.1 schema defines every path, query parameter, request field, and response field `verctl-registry` relies on (`owners`, `versions`, `trusted_publishing/github_configs` list and create, and `ApiErrorResponse`).

#### Scenario: Live crates.io OpenAPI check catches a removed field

- **WHEN** the contract verifier runs against an OpenAPI document missing `trustpub_data` on `GET /api/v1/crates/{name}/versions`
- **THEN** it exits non-zero naming the missing path and field
