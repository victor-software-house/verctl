# Locked rustdoc generation for semver checks

## Why

`verctl semver` currently shells out to `cargo semver-checks --baseline-version <ver>`.
Inside `cargo-semver-checks`, both the current workspace crate and the crates.io baseline are compiled through empty placeholder manifests with no `Cargo.lock` (`cargo update` and `cargo metadata` against crates.io).
That causes three compounding failures:

1. Cargo's `min-publish-age` cooldown blocks our own freshly released baselines and any recently published transitive dependency even when `Cargo.lock` already pins it.
2. `verctl semver` falls back to scraping Cargo's stderr and retrying with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`, which dumps misleading errors, bypasses the cooldown globally on retry, and compiles every crate twice (17+ minutes on this workspace).
3. Dependency resolution inside `cargo-semver-checks` is unlocked and non-deterministic across CI runs.

## What Changes

- Own locked, deterministic rustdoc JSON generation inside `verctl semver` for both the current workspace and the baseline release git tag.
- Add `verctl_git::extract_tag_tree` to resolve each baseline release tag locally or fetch it on demand from `origin`, and materialize its tree (including its committed `Cargo.lock`) into a temporary directory.
- Generate `current.json` and `baseline.json` with `cargo doc --lib --no-deps` (`--locked` whenever `Cargo.lock` is present), matching `cargo-semver-checks`'s heuristic feature filter and rustdoc JSON flags, sharing one build target directory per tree so workspace dependencies compile once and reuse the remote cache.
- Invoke `cargo semver-checks --current-rustdoc <current.json> --baseline-rustdoc <baseline.json> --package <name> --release-type minor` purely as an offline diff engine.
- Remove the reactive cooldown stderr-scraping retry, `CARGO_TRUSTED_OWNERS` lookup, and `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` bypass from `verctl semver`.

## Capabilities

### Modified Capabilities

- `semver-check`: Build locked rustdoc JSON for current and baseline git tags, diff offline with `cargo-semver-checks`, and remove the reactive cooldown retry and `CARGO_TRUSTED_OWNERS` requirements.

## Impact

- `verctl-git/src/lib.rs`: `extract_tag_tree` helper for local lookup, targeted tag fetch, and tree extraction.
- `verctl-release/src/semver_check.rs`: locked rustdoc JSON builder, manifest discovery, heuristic feature selection, and offline `cargo semver-checks` diff invocation; removes reactive retry logic.
- `verctl-core/src/cooldown.rs`: remove unreleased `cooldown_rejected_versions` helper while keeping `0.9.0` public items intact.
- `.ctl/operator/instructions.md.jinja`, `verctl/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, `skills/verctl/SKILL.md`, and `openspec/specs/semver-check/spec.md`: document locked rustdoc generation and tag-backed baselines.
- Linked task: [`VER-168`](../../../../tasks.yaml).
