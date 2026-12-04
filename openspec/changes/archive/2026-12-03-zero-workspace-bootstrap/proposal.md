# Bootstrap 0.0.0 Cargo workspaces and initial `.ctl/ver.yaml` adoption

Queue row: `VER-172`.

## Motivation

A new Cargo workspace starting at `0.0.0` hits two separate blocks when adopting `verctl`.

1. `verctl check registry` rejects the pull request that adds `.ctl/ver.yaml` for the first time.
   Its origin check reads only whether each member's `Cargo.toml` exists on the default branch.
   Because the workspace manifests already sit on the default branch before `.ctl/ver.yaml` exists, `check registry` marks all workspace crates as `Origin::DefaultBranch` (`State::Missing`) and tells the operator to run `verctl release bootstrap` on the default branch, where `.ctl/ver.yaml` does not exist yet.
   The same block hits a pull request that adds an existing manifest to `.ctl/ver.yaml`, removes `publisher: none`, or removes `publish = false` from a workspace crate.
2. `verctl release bootstrap` and `verctl release --new` refuse to plan a Cargo workspace at `0.0.0`.
   `pending::zero_planned` rejects any package with workspace members, so only standalone crates can reserve names and register crates.io trusted publishing at `0.0.0`.
   In addition, a `0.0.0` placeholder release that declares `assets` in `.ctl/ver.yaml` requires binary tarballs on `v0.0.0`, which causes local `verctl release bootstrap` to fail without `--skip-assets` and leaves a mutable `v0.0.0` release incomplete in `check registry`.

## Changes

1. Generalize `pending::zero_planned` to accept any crates.io package at `0.0.0`, standalone or Cargo workspace.
   A package joins when every upload targets crates.io, no member exists on crates.io without `0.0.0`, and either a member is listed at `0.0.0` or `new_crates` allows a missing member.
2. Skip declared binary assets and packslip bundles in `pending` and `publish` when the carrier package version is unreleased (`0.0.0`), matching how `0.0.0` already skips `CHANGELOG.md` headings.
3. Classify a crate as `Origin::DefaultBranch` in `registry_check` only when the default branch's tip already published it under `.ctl/ver.yaml`.
   The tip must contain the config file, declare that package with a publisher other than `none`, and carry a publishable Cargo manifest (`publish` neither `false` nor `[]`).
4. Add unit and integration tests covering `0.0.0` workspace bootstrap, asset skipping at `0.0.0`, and pull requests introducing `.ctl/ver.yaml` or enabling publishing on existing crates.
5. Update `.ctl/operator/instructions.md.jinja`, `crates/verctl/src/instructions.md`, `.ctl/templates/SKILL.md.jinja`, and `skills/verctl/SKILL.md` to match the widened `0.0.0` and `check registry` rules.
