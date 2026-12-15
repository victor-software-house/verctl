# Tasks: Asset target step limits and command environment

## 1. Configuration

- [x] 1.1 Add `StepTimeout` and `AssetTarget.timeout_minutes` and `AssetTarget.env` in `crates/core/src/config/assets.rs`, with `env_names_are_sound` in `crates/core/src/config/validate_assets.rs` and `process::is_credential` in `crates/core/src/runtime/process.rs`.
  Proof: `a_target_sets_its_step_limit_and_command_environment` and `a_target_refuses_an_unusable_step_limit_or_variable` in `crates/core/src/config/tests/assets.rs` pass in CI.

## 2. Release assets

- [x] 2.1 Run every command of a target through `crates/release/src/assets/commands.rs`, with the target's variables and step limit.
  Proof: `raw_target_commands_see_its_env_and_the_plan_carries_its_limit` in `crates/release/src/assets/tests/packaging.rs` passes in CI.
- [x] 2.2 Carry three step limits as `timeout_minutes` on each pending asset row, and read it as the `assets` job's `timeout-minutes` in `.github/workflows/release.yml`.
  Proof: `it__drafts__drafts_draft_at_head_planned.snap` shows `"timeout_minutes":45` and passes in CI.

## 3. Documentation

- [x] 3.1 Describe `timeout_minutes` and `env` in `crates/cli/templates/instructions.md.jinja` and `crates/cli/templates/SKILL.md.jinja`, and add a patch changeset.
  Proof: `ver instructions` and `ver skill` render both keys.
