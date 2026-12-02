# Tasks

## 1. Baseline tag extraction in `verctl-git`

- [ ] 1.1 Add `verctl_git::extract_tag_tree(root, tag, dest, fetch) -> Result<PathBuf>` supporting local lightweight/annotated tags, targeted tag fetch from `origin` (preserving full clones and using depth 1 on shallow clones), and subdirectory root mapping.
- [ ] 1.2 Add unit tests in `verctl-git` for local lightweight/annotated tag extraction, fetching a missing tag from a local `file://` origin on both full and shallow clones, and failing clearly on an absent tag.

## 2. Locked rustdoc JSON generation and offline diff in `verctl-release`

- [ ] 2.1 Replace reactive `cargo semver-checks --baseline-version` invocation and cooldown retry in `verctl-release/src/semver_check.rs` with locked `cargo doc --lib --no-deps` rustdoc JSON generation for both current and extracted baseline tag trees, sharing one target directory per tree, followed by offline `cargo semver-checks --current-rustdoc <current> --baseline-rustdoc <baseline> --package <name> --release-type minor`.
- [ ] 2.2 Remove unreleased `cooldown_rejected_versions` from `verctl-core/src/cooldown.rs` while preserving `0.9.0` public API compatibility (`COOLDOWN_OFF`, `cooldown_rejections`).
- [ ] 2.3 Add unit tests for heuristic feature selection, `[lib]` target resolution, baseline manifest discovery across moved crate directories, and rustdoc environment construction.

## 3. Operator surfaces, changeset, and live verification

- [ ] 3.1 Update `.ctl/operator/instructions.md.jinja`, `.ctl/templates/SKILL.md.jinja`, regenerated `verctl/src/instructions.md` and `skills/verctl/SKILL.md`, `tasks.yaml` (`VER-168`), and add a patch `.changeset/` fragment.
- [ ] 3.2 Verify in CI (`Publish checks` running `verctl semver` against `v0.9.0` with `CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE=3 days` and zero cooldown retries).
