# Tasks

CI on the pull request runs every compile, format, lint, deny, semver, and test check.

## 1. Live `staging.crates.io` smoke workflow

- [x] 1.1 Add `.github/workflows/staging-smoke.yml` (`workflow_dispatch` + weekly schedule) running `verctl` publish and trust checks against `https://staging.crates.io/api/v1` and `https://index.staging.crates.io`.
  Verify: `lint:workflows`, `lint:workflow-policy`, and `policy` pass in PR CI.
- [x] 1.2 Document staging token minting and run one live `workflow_dispatch` smoke check against `staging.crates.io` before cutting stable `0.9.1`.
  Verify: live staging smoke run completes green.
