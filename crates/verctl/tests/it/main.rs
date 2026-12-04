//! Consolidated integration test suite for `verctl`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers fail fast on broken fixtures"
)]

mod common;

mod action_publish;
mod assets;
mod building_blocks;
mod bump;
mod candidates;
mod cargo_parity;
mod changelog;
mod completion;
mod content;
mod dependents;
mod drafts;
mod examples;
mod first_publish;
mod fragment;
mod gate;
mod lockfile;
mod prepare_stage;
mod publish;
mod publish_hooks;
mod registry;
mod release;
mod served;
mod staging_smoke;
mod status;
mod steps;
mod usage;
mod versions;
