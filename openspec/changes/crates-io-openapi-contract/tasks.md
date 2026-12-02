# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. OpenAPI contract verifier and offline tests

- [ ] 1.1 Implement the crates.io OpenAPI 3.1 contract checker validating all endpoints, parameters, request bodies, and response fields `verctl-registry` relies on.
  Verify: offline unit tests pass on a valid schema fixture and fail naming the missing field when a relied-upon path or property is removed.

## 2. Scheduled live contract workflow

- [ ] 2.1 Add a weekly scheduled and `workflow_dispatch` GitHub Actions workflow fetching `https://crates.io/api/openapi.json` and running the contract checker.
  Verify: `lint:workflows`, `lint:workflow-policy`, `policy`, and a manual dispatch run against live `https://crates.io/api/openapi.json` pass.
