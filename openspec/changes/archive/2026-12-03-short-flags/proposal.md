# Proposal: short forms for hand-typed flags

## Motivation

Before this change only five verctl flags had short forms (`-d`, `-c`, `-n`, `-f`, and `-a` on `check`), forcing operators to type long options like `--pr`, `--skip-assets`, `--vendored`, `--new`, and `--allow-token-publish` by hand.
This change implements `VER-137`.

## Changes

- Add collision-free short forms to every hand-typed flag across `status` (`-v`, `-s`, `-N`), `version` (`-p`, `-P`), `release` and `release bootstrap` (`-s`, `-r`, `-a`, `-N`, `-W`, `-B`), `release asset` (`-v`), and `release bootstrap` / `release trust` (`-T`).
- Keep CI-only options (`--min-version`, `--github-output`, `--declared-assets`, `--stage-missing`, `--registry-token-env`, `--crates-io-api`, `--crates-io-index`, `--release-wait`, `--prebuilt-self`, and all `release packslip` options) long-only.
- Add collision, parse, and long-only regression tests in `crates/verctl/src/cli/tests.rs`.
- Update operator instructions, the bundled skill, `openspec/specs/env-flags/spec.md`, `.changeset/short-flags.md`, and archive `VER-137` in `tasks.yaml`.
