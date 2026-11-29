# Tasks

The pull request's CI verifies every compile, format, lint, and test task.

## 1. Flags

- [ ] 1.1 `--min-version` is global and fails an older verctl before any verb runs.
  Verify: `cli::tests::min_version_is_a_global_semver_option` and `tests::min_version_orders_candidates_below_their_release` pass in CI.
- [ ] 1.2 `status --github-output` writes `verctl-version`, and `status` takes no `--mise-ignored-config-paths`.
  Verify: `a_config_with_no_packages_has_no_package_assets_to_plan` passes in CI, and `rg -- 'mise-ignored-config-paths' src/cli.rs src/main.rs` finds nothing.
- [ ] 1.3 `release asset --prebuilt-self` packs the running verctl for its own triple and refuses another version; `--prebuilt` and `--prebuilt-triple` are gone.
  Verify: `prebuilt_self_packs_this_verctl_only_for_its_own_triple`, `prebuilt_self_refuses_another_version`, `own_build_packs_only_at_its_own_version` and `cli::tests::release_asset_takes_prebuilt_self` pass in CI.

## 2. Workflow and docs

- [ ] 2.1 The `assets` job sets `VERCTL_PREBUILT_SELF` and has no triple step.
  Verify: `mise run lint:workflows` and `mise run lint:workflow-policy` pass in CI.
- [ ] 2.2 The instructions, the skill, the README and `AGENTS.md` describe the new flags and none names `--prebuilt-triple`.
  Verify: `verctl check served` passes in CI, and `rg -- '--prebuilt-triple|VERCTL_PREBUILT_TRIPLE' src skills .ctl README.md AGENTS.md` finds nothing.
- [ ] 2.3 A `.changeset/` patch fragment.
  Verify: `verctl check` passes in CI.

## 3. Proof

- [ ] 3.1 The self-release of the merge packs each platform's tarball through `--prebuilt-self`.
  Verify: the release run's link, recorded here, shows no `cargo build` in a glibc `assets` leg.
