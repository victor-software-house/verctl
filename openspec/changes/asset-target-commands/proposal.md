# Asset target step limits and command environment

Queue row: `VER-200`

## Motivation

`ver release asset` ran every long build step of every target under one fixed 15-minute limit, and the `release.yml` asset job stopped at 45 minutes.
A static Swift build for `linux-arm64` with a cross-compiled BPF object took 15 minutes 49 seconds in its `build` step on a hosted `ubuntu-26.04` runner, so the step was killed although the job had time left.

Targets also had no way to set a variable on the commands they run.
An Xcode project that needs a specific Xcode on the `xcode-27` image needs `DEVELOPER_DIR` on `prepare`, `build`, `xcodebuild`, `pkgbuild` and the verification tools alike, and a hand-written workflow step could not reach the commands `ver` starts.

## Changes

1. `assets.<target>.timeout_minutes`, from 1 to 120 and 15 when omitted, limits each long step of that target: `prepare`, `build`, each `generated` command, and the Xcode archive and export.
2. The `assets` job of `release.yml` takes its `timeout-minutes` from the pending asset matrix row, three times the target's limit, so the default stays 45 and 120 reaches the 360 minutes a hosted job may run.
3. `assets.<target>.env` sets variables on every command that target runs, including signing, notarization, packaging and verification.
   The load refuses a name that is not letters, digits and `_` or starts with a digit, and a credential variable that every child command starts without.
4. The instructions and the skill describe both keys, and a changeset ships them as a patch.
