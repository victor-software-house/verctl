# Asset target step limits and command environment

Queue row: `VER-200`

## Motivation

`ver release asset` ran every long build step of every target under one fixed 15-minute limit, and the `release.yml` asset job stopped at 45 minutes.
A static Swift build for `linux-arm64` with a cross-compiled BPF object took 15 minutes 49 seconds in its `build` step on a hosted `ubuntu-26.04` runner, so the step was killed although the job had time left.

Targets also had no way to set a variable on the commands they run.
An Xcode project that needs a specific Xcode on the `xcode-27` image needs `DEVELOPER_DIR` on `prepare`, `build`, `xcodebuild`, `pkgbuild` and the verification tools alike, and a hand-written workflow step could not reach the commands `ver` starts.

## Changes

1. `assets.<target>.timeout_minutes`, from 1 to 80 and 15 when omitted, limits each long step of that target: `prepare`, `build`, each `generated` command, and the Xcode archive and export.
2. `ver status --github-output` writes `job_timeout_minutes` on each `assets` row: four step limits plus 30 minutes, so 90 by default and 350 at 80.
   The `assets` job of `release.yml` reads it as its `timeout-minutes`, so a caller of this `release.yml` needs this `ver` or newer.
3. `assets.<target>.env` sets variables on every command that target runs, including signing, notarization, packaging and verification.
   The load refuses a name that is not letters, digits and `_` or starts with a digit, and a credential variable that every child command starts without.
4. The instructions and the skill describe both keys, and a breaking-patch changeset ships them.
