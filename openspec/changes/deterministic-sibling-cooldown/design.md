# Design: Deterministic workspace sibling cooldown

## Context

`verctl_core::members::in_publish_order` already reads `cargo metadata --no-deps --offline` and computes `edges[at]`, the exact list of published workspace members that member `at` depends on through normal, build, or versioned dev dependencies.

## Decisions

1. **Carry `workspace_deps` on `Member` and `Upload`.**
   Both structs are `#[non_exhaustive]`, so adding `pub workspace_deps: Vec<String>` is non-breaking and costs zero extra subprocesses.
   The list is sorted and deduplicated from `edges[at]` (using the published crate names).

2. **Disable publish-age cooldown up front only for locked sibling dependents.**
   `publish_checked` includes `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` in the first and only upload env when:
   - `!upload.workspace_deps.is_empty()`, and
   - `upload.argv` contains `--locked` or `--frozen`.
   Leaf crates (`workspace_deps.is_empty()`), standalone packages, and unlocked publishers run with cooldown untouched.

3. **Remove `past_cooldown` from `publish.rs`.**
   No doomed first attempt runs, no red Cargo error prints during normal workspace releases, and `publish` no longer depends on parsing Cargo's English stderr wording.
   `verctl_core::cooldown` stays intact for `semver_check.rs`, which still uses `cooldown_rejections` for trusted-owner retries.
