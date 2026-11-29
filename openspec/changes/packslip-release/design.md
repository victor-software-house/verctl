# Design

## Context

See [proposal.md](proposal.md) for why, and [`release-packslip`](specs/release-packslip/spec.md) for what.

The `publish` job downloads the tarballs the asset jobs built into `$RUNNER_TEMP/assets`, then `verctl release` uploads them to the draft Release and publishes it, which creates the tag.
On a rerun the asset jobs build only the tarballs the draft lacks, so the directory can contain a subset.

The [packslip action][action], pinned at [v1.11.5][action-tag] by commit, attests each file, writes and signs `packslip.sigstore.json`, and with `upload: false` leaves the upload to the caller.
It reads a [release.toml][release-toml] through its `manifest` input and takes the project, version, tag and commit from its other inputs, which replace the file's values.

## Decisions

### 1. The manifest is packslip's own file

A repository commits a packslip release.toml, `.ctl/packslip.toml` by convention, and names it in `.ctl/ver.yaml`:

```yaml
packslip: .ctl/packslip.toml
```

The file contains what does not change per release, such as this repository's:

```toml
bin = ["verctl"]

[[resource]]
kind = "completion"
exec = ["verctl", "completion", "{shell}"]
shells = ["bash", "zsh", "fish"]

[[resource]]
kind = "skill"
name = "verctl"
repo = "skills/verctl"
```

verctl checks only that the path is tracked, as it does for a template.
packslip validates the file when it signs.

Alternative: a `packslip` schema in `.ctl/ver.yaml` that verctl turns into flags.
It lost because every packslip key would need verctl code, and verctl would copy a schema packslip already owns.
The cost is that a mistake in the file shows only in the `publish` job; the draft then stays incomplete, and a rerun after the fix finishes it.

Disable path: omit `packslip`.

### 2. Platforms come from the files

packslip reads the os and architecture from each file name, so `verctl_0.9.0_linux_arm64.tar.gz` and `verctl_0.9.0_macos_arm64.tar.gz` need nothing more.
It takes the C library from a `musl` or `gnu` word in the name ([C library][c-library]).
Without one, it reads the executables `bin` names: a glibc build records `gnu`, and a static build records none, which fits glibc and musl hosts.

verctl therefore adds no platform field, and a new target is a declaration only.

Two targets for one os and architecture, such as a glibc and a musl build, would render the same name.
A target may set `tarball`, its file name template, with `{bin}`, `{version}`, `{os}` and `{arch}`, where `{os}` renders `macos` for `darwin` as in the default name.
With the `musl` word in its name, the musl build below records `musl`, so a glibc host takes `linux-x64` and a musl host takes `linux-x64-musl`:

```yaml
runners:
  x64:
    labels: [ubuntu-26.04]

assets:
  linux-x64: {}
  linux-x64-musl:
    runner: x64
    os: linux
    arch: x64
    triple: x86_64-unknown-linux-musl
    tarball: "{bin}_{version}_linux_x64_musl.tar.gz"
```

A musl build also sets its own `prepare` and `build` for its C toolchain.
A target's value replaces the shared `assets.prepare` or `assets.build` for that target alone, and a target without one takes the shared value, or the stock rust recipe.
This was not possible before [VER-149][ver-149]: both keys sat on the shared `assets` block only.
The default stays `{bin}_{version}_{os}_{arch}.tar.gz`, so no existing name changes.
Two targets that render the same name fail the load.

Alternative: `os`, `arch` and `libc` per target in packslip's spelling, written into the manifest.
It lost because verctl would keep a table in step with packslip's vocabulary, and the libc a file claims could differ from what it loads.

### 3. The bundle covers every tarball on the Release

The bundle must cover every tarball of the Release, including those an earlier run uploaded and this run did not build.
`plan` outputs `uploaded`, the declared tarballs already uploaded to the draft, and none when there is no draft yet.

The `publish` job passes `uploaded` to the action's `download` input, which runs `gh release download`.
gh finds a draft by its pending tag when the token has push access ([gh draft lookup][gh-draft]).
It signs the tarballs this run built and the ones it downloaded, and writes `packslip.sigstore.json` into `VERCTL_ASSETS_DIR`.
`verctl release` uploads the bundle from there.

Alternative: a `verctl release download` verb that fills the directory from the draft.
It lost because it repeats a draft lookup gh already does.

Alternative: rebuild every tarball on each rerun.
It lost because a rebuilt tarball's digest differs from the one already on the draft, and an uploaded asset is not replaced.

With `packslip` set, `packslip.sigstore.json` is a declared asset of the Release that carries the tarballs, so `pending` counts its draft incomplete until the bundle is uploaded.

The `plan` also writes `packslip` (the manifest path, empty when unset), `version`, the asset `tag`, and `commit`, which the workflow hands to the action as its `manifest`, `version`, `tag` and `commit` inputs.
The signing step runs only when `packslip` and `declared` are both set.
The bundle is written into `VERCTL_ASSETS_DIR`, which the job now sets and creates whenever the plan names a manifest, since a rerun whose tarballs are all on the draft builds none.

`verctl release` treats the bundle apart from the tarballs.
A tarball that is neither on the Release nor in the directory fails the run before it writes anything, as before.
A bundle that is missing is a warning, `draft <url> lacks packslip.sigstore.json`: the run uploads the tarballs and publishes to the registries, leaves the draft with no tag, and a rerun signs again and publishes it.

### 4. verctl's reusable workflow signs

The signing identity is `victor-software-house/verctl/.github/workflows/release.yml`.
packslip accepts a reusable workflow of another repository when the certificate's source repository is the project's ([forge identity][forge]).
mise pins that signer for each project on first use; a project that later releases from another workflow is a signer change its consumers accept with `mise packslip forget`.

Alternative: each caller signs in its own workflow.
It lost because every repository would carry the same steps.

### 5. Build provenance is on from the first release

The action attests each tarball, which needs `attestations: write` on the `publish` job.
GitHub checks a called job's permissions when the run starts, so a caller grants it in the same change that moves its pin to the verctl release adding this job.

Alternative: `attest: false`.
It lost because mise refuses a later release that drops provenance a consumer has seen, so starting without it would block adding it later.

### 6. Completions run the installed binary

A ctl-core CLI prints its registration script with `<bin> completion <shell>` for bash, zsh and fish.
mise runs the `exec` entry on the first TAB, caches the output per version ([completion sources][mise-exec]), and the script calls the binary by name through PATH, which mise points at the active version.
A static file would need a generation step in each asset job.

### 7. Skills are declared, and linking them is the consumer's choice

The `skill` entry is a `repo` source pinned to the release commit, so mise fetches it into the install directory and nowhere else.
Linking it into an agent's skill directory with `mise skills sync` is each consumer's choice.

### 8. A prebuilt binary packs only for a matching triple

verctl's own release builds verctl once per runner, with `cargo build --release` on that runner, and each asset job packs that build instead of compiling.
The build is for the runner's host triple, so a musl target of the same os and arch must compile with its own recipe, and a glibc binary must never ship in a musl tarball.

`release asset --prebuilt-triple <triple>` (`VERCTL_PREBUILT_TRIPLE`) names the triple `--prebuilt` was built for.
A target with another triple builds with its own `prepare` and `build` and packs nothing prebuilt, and without the option `--prebuilt` packs for every target as before.
The workflow passes the runner's host triple, read with `rustc -vV`, because the build job ran on the same runner type.

Alternative: a rule in the workflow alone, comparing the matrix triple with the runner's.
It lost because the matrix GitHub sees holds only each target's id and labels, by design, and a Rust function is covered by a test.

### 9. Placement beside `assets`

`packslip` sits at the top level beside `assets` today.
The [release-state-machine](../release-state-machine/design.md) migration moves both into `packages[]`.

### 10. A private repository signs with a key and no log entry

The [packslip action][action] signs keyless only: it has no key input.
When the caller passes the `packslip-key` secret, the `publish` job skips the action and runs the packslip CLI at the version the action pins.
It installs the CLI as the action does, from a checkout of `jdx/packslip` at the action's commit.
That checkout's `scripts/install-packslip.sh` checks the release archive against the digests the checkout pins, and against its build attestation.
The script then adds the binary to `PATH`, and the step removes the checkout so that the `Publish` step finds nothing extra in the workspace.
No step before the signing one sees the key.
The version, the manifest, the tag, the version commit, the source repository and the download URL base are the values the action passes.
The CLI call adds [`--key` and `--no-log`][create] and, as the action does, `--provenance` links to each tarball's attestation and `--notes-url`.

The steps, in order, run only when the plan names a manifest and declared tarballs, and the secret is set:

1. Fetch the tarballs `uploaded` lists with `gh release download`, as the action's `download` input does, and list them with the tarballs this run built.
2. Attest those files with [`actions/attest-build-provenance`][attest], pinned by commit at the version the action pins.
   A private repository's attestations use GitHub's private Sigstore instance, which GitHub offers on Enterprise Cloud.
3. Check out `jdx/packslip` at the action's commit into `.packslip-action`, and run its install script.
4. Write the secret to a `0600` file under `$RUNNER_TEMP` and run `packslip create` into `$RUNNER_TEMP/assets`.
5. Delete the file in a step that runs whatever happened before it.

The job's own `env` entry `PACKSLIP_KEY_SET` marks the mode, because an `if` cannot read a secret.
The keyless step gains `env.PACKSLIP_KEY_SET != 'true'` and is otherwise unchanged.

A consumer pins the public key, the line of the `release.pub` that `keygen` wrote, as the `pubkey` tool option, and sets `allow_unlogged = true` ([`pubkey`][mise-pubkey], [`allow_unlogged`][mise-unlogged]).

Override and disable: passing the secret turns key mode on and leaving it unset keeps keyless signing.
Switching a project from keyless to key is a signer change its consumers accept, as in decision 4.

Alternative: `mise exec packslip@1.11.5 --` in the signing step.
It lost because mise checks no digest pinned in this workflow, a caller with a locked mise configuration needs the lock switched off, and the binary would run beside the key.

Alternative: a boolean input that selects the mode.
It lost because the mode needs the secret anyway, and a boolean could name a mode the secret does not back.

Alternative: signing in the caller's own workflow.
It lost for the reason in decision 4.

Alternative: waiting for the action to take a key input.
It lost because the release path should not depend on a change in another project.

## Risks

1. A consumer needs a mise with the `packslip:` backend; a private repository also needs mise's GitHub sign-in.
2. A release that fails between upload and publish leaves a draft without its bundle; the next run downloads the tarballs and signs again.
3. The key-signing steps run only in a release of a repository that passes the secret, so a mistake in them shows then, and a rerun after the fix finishes the draft.
4. GitHub attestations for a private repository need Enterprise Cloud; on another plan the attest step fails and the repository cannot use key mode.

[ver-149]: ../../../tasks.yaml
[action]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/action.yml
[action-tag]: https://github.com/jdx/packslip/tree/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5
[release-toml]: https://github.com/jdx/packslip/blob/9223893b5a001b60a28610d88dac519a34ee9b07/content/docs/release-toml.md
[c-library]: https://github.com/jdx/packslip/blob/9223893b5a001b60a28610d88dac519a34ee9b07/content/docs/release-toml.md#c-library
[gh-draft]: https://github.com/cli/cli/blob/aec38089147ae38264668843fa6126022c56a0e4/pkg/cmd/release/shared/fetch.go#L182-L237
[forge]: https://github.com/jdx/packslip/blob/9223893b5a001b60a28610d88dac519a34ee9b07/src/forge.rs#L1-L19
[mise-exec]: https://github.com/jdx/mise/blob/8e9f47c9c7166f3f6d92df0b7724ab2dbf16381b/src/packslip.rs#L1725-L1760
[create]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/src/main.rs
[attest]: https://github.com/actions/attest-build-provenance/tree/4d101475d8b20a2381f78447822ac1eab6504dd8
[mise-pubkey]: https://github.com/jdx/mise/blob/8e9f47c9c7166f3f6d92df0b7724ab2dbf16381b/docs/dev-tools/backends/packslip.md#pubkey
[mise-unlogged]: https://github.com/jdx/mise/blob/8e9f47c9c7166f3f6d92df0b7724ab2dbf16381b/docs/dev-tools/backends/packslip.md#allow-unlogged
