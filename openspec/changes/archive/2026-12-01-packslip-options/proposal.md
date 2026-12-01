# Configure each part of the packslip per repository

## Motivation

[packslip-release](../2026-12-01-packslip-release/proposal.md) ships a signed packslip with each Release that has assets.
Several of its parts are fixed, and the operator asked that every one be configurable per repository (operator, 2026-11-30):

1. Provenance is always on in keyless mode.
2. Host minimums, such as `os_min` or `glibc_min`, cannot be set: packslip takes them per artifact, by a file name that changes every version.
3. A tarball contains only the binary, so a usage spec or man page cannot ship in it.
   mise installs a man page only from a file.
4. Only verctl's reusable workflow signs keyless; a hand-written workflow has no step to sign with.
5. Keyless and key signing are two paths: the `jdx/packslip` action with the `uploaded` output, and `verctl release sign` with its own download.

Queue row: [VER-156][ver-156].

## Changes

1. `packslip` becomes a mapping of `manifest`, `attest` and `pubkey`.
   The path form `packslip: .ctl/packslip.toml` is refused.
2. An asset target may set `packslip`, a table verctl copies into that target's `[[artifact]]` entry.
3. `assets.generated` lists files written from a command's output and packed beside the binary.
4. `verctl release packslip` replaces `verctl release sign`.
   It downloads the draft's tarballs, writes the release.toml with each target's entry, and runs `packslip create` keyless or with the key.
5. The `publish` job drops the `jdx/packslip` action and the `uploaded` output.
   It attests this run's tarballs when `attest` is `true`, then runs `mise run ver release packslip`.
6. `actions/packslip` runs the same two steps in a hand-written workflow.

## Capabilities

### New Capabilities

- `packslip-signing`: the signing verb's keyless and key modes, and the verification of the bundle it signs.

### Modified Capabilities

- `release-packslip`: the mapping, per-target tables, generated files, the download of the draft's tarballs, attesting, and the action for hand-written workflows.
- `release-sign`: removed; `release packslip` covers it.

## Impact

1. Code: `src/config.rs`, `src/assets.rs`, `src/pending.rs`, `src/sign.rs` renamed for the verb, `src/cli.rs`, `src/main.rs`, `src/presentation.rs`, tests.
2. Workflow: `.github/workflows/release.yml` loses the action step and `uploaded`.
   `actions/packslip` is new, and `mise.release.toml` installs packslip for verctl's own lane.
3. This repository: `.ctl/ver.yaml` takes the mapping, each target's minimum, and the usage spec under `assets.generated`.
4. Docs: `src/instructions.md` and its template, the operator skill, the README, `examples/ver.yaml` and `examples/workflows/release.yml`.
5. Callers: a caller with `packslip: <path>` rewrites it as `packslip: { manifest: <path> }` when it takes this release.
   This is a breaking change, shipped as a candidate of the next minor.

[ver-156]: ../../../../tasks.yaml
