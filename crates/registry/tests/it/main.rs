//! Consolidated integration tests for `verctl-registry` (real JS packer E2E
//! and ToS-clean live npm + Sigstore Staging smoke checks).

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests fail fast on broken fixtures or smoke regressions"
)]

mod npm_live_smoke;
mod npm_packer_e2e;
