# Proposal: rewrite out-of-range workspace dependent requirements

## Motivation

When a workspace package moved past a dependent's explicit dependency requirement, `verctl version` left the stale requirement untouched and `verctl check versions` rejected manual fixes not covered by a pin.
This change implements `VER-105`.

## Changes

- Add `verctl_core::dependents` (`plan_rewrites` and `apply_rewrites`) for format-preserving Cargo (`toml_edit`) and npm/Bun (`jsonc_parser` CST) dependency requirement rewrites that keep operator, workspace prefix, and component precision while skipping dynamic workspace/catalog specs and in-range requirements.
- Extend `prepare::plan_with_dependencies` and `prepare::apply_plan` to cascade dependent patch bumps to a fixed point and apply requirement rewrites in both `verctl version` and `content::Replay::run`.
- Render `Updated dependencies:` sections through `changelog::render_dependencies` in `release::changelog_sections_with_dependencies` and `release::write_changelogs_with_dependencies`, wired into both `verctl version` and `verctl version --dry-run`.
- Add unit tests in `crates/verctl-core/src/versioning/dependents/tests.rs` and end-to-end integration tests in `crates/verctl/tests/it/dependents.rs`, update operator docs and `README.md`, add `.changeset/dependent-requirement-rewrites.md`, and archive `VER-105` in `tasks.yaml`.
