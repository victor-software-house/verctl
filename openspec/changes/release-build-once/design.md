# Design

## Context

See [proposal.md](proposal.md) for why, and [`release-asset-prebuilt`](specs/release-asset-prebuilt/spec.md) for what.

`self-release.yml` builds verctl once per runner OS and architecture and uploads `verctl-<runner.os>-<runner.arch>`.
Every `release.yml` job downloads the build of its own runner into `${{ runner.temp }}/verctl-build`, and `mise.release.toml` puts that folder first on `PATH`.
The `assets` job then runs `verctl release asset`, whose `build` compiles the target again.

## Decisions

### 1. `--prebuilt-self` on `release asset`

`assets::build` takes the optional path of a prebuilt binary, and `--prebuilt-self` passes the running verctl's.
The change `release-workflow-flags` replaced the first form, `--prebuilt <path>`.
With it, `prepare` and `build` are skipped, the file is copied as `{bin}` with mode `0755` into a fresh directory, and `tar` cuts the tarball from there.
The tarball name and layout are the ones a build gives: one entry named `{bin}`.

1. The target must pack the one binary.
   A target or recipe that packs `files` under `dir` fails, naming the target, because a prebuilt binary replaces only the one-binary pack.
2. The path must be a file.
3. `--prebuilt-self` conflicts with `--vendored`, whose archive packs more than one file.
4. The report gains a `prebuilt` field, the path, only when the flag is set, so the existing JSON stays the same.
5. The fresh directory is `.verctl-prebuilt-{id}` under the repository root, removed once `tar` ends.
   `tempfile` is a development dependency, so a system temp directory would need a new runtime dependency.

Alternatives considered:

1. **Point `assets.binary` at the downloaded file and set `assets.build` to a no-op in `.ctl/ver.yaml`.**
   It lost because it changes the declared recipe for every version commit, so an older commit would pack this run's binary under its own tag.
2. **Upload the tarball from the workflow with `gh release upload`.**
   It lost because `release asset` owns the tarball name, the draft lookup, and the skip of an asset already uploaded.
3. **Reuse the binary inside `build` when it finds one on `PATH`.**
   It lost because it is a hidden behaviour a consumer cannot see or turn off.

Public override and disable path: omit `--prebuilt-self`, or set `VERCTL_PREBUILT_SELF=false`, and `release asset` builds as before.

### 2. When the workflow reuses the build

The `Build the tarball` step sets `VERCTL_PREBUILT_SELF` to `true` when `inputs.verctl-artifact` is set.
The build job compiled `github.sha`, and `--prebuilt-self` refuses a release of another version than the running verctl's.
So a tarball never contains a binary of another version.

The release names that same commit, so a binary is never built from newer source than its tag.
verctl plans only the versions HEAD has, with HEAD as the plan commit (`src/pending.rs:311-314`), and every job checks out the run's commit.
publish creates the draft with `target_commitish` set to HEAD (`src/publish.rs:1085-1089`, `src/github.rs:670-675`), and GitHub creates the tag there when it publishes the draft.

A tag or a published Release at another commit fails publish before any upload (`src/github.rs:590-612`).
So a commit above the version commit at the same version is itself the commit the tag names.

Each platform's asset runs on the runner whose OS and architecture the build job used.
The `linux-x64` target's triple is the host triple of `ubuntu-26.04`, and `linux-arm64`'s is the host triple of `ubuntu-26.04-arm`, so the host build is the target build.
`darwin-arm64` is `xcode-27`, which is arm64.

Alternative considered: compare the version commit with the run's commit in the workflow, and compile an older version commit from its own tree.
It lost because the comparison takes a shell step, and `--prebuilt-self` already fails a release of another version inside verctl.

Public override and disable path: a caller that omits `verctl-artifact` sets `VERCTL_PREBUILT_SELF=false`.
Every target then compiles, and the mbx step stays for those runs.

### 3. `--locked` in `mise run build`

The stock asset build passes `--locked`, and the reused binary is the `mise run build` output.
Without `--locked` a stale `Cargo.lock` would build and ship a binary the lock does not describe.

### 4. Ubuntu 26.04 defaults

Every default GitHub-hosted Ubuntu label verctl owns changes to `ubuntu-26.04` or `ubuntu-26.04-arm`.
`nscloud-ubuntu-24.04-*` Namespace labels are not GitHub-hosted defaults and stay.
CHANGELOG entries and archived changes keep the labels they recorded.

A Linux tarball built on the defaults links the glibc of Ubuntu 26.04.
The changeset records that requirement.

Alternative considered: keep `ubuntu-latest`, which GitHub moves on its own schedule.
It lost because the default would change the glibc of the tarballs without a commit in this repository.

Public override and disable path: a caller sets the `runner` input of `release.yml`, `ci.<job>.runners`, or `runners.<name>.labels`, and a built-in target takes `runner: <name>`.
