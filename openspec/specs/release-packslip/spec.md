# release-packslip Specification

## Purpose

How `.ctl/ver.yaml` configures packslip manifests, provenance attestation, per-target tables, and generated asset files.

## Requirements

### Requirement: A declared packslip manifest makes the bundle a declared asset

When `.ctl/ver.yaml` sets `packslip`, verctl SHALL require the path to name a tracked file.
verctl SHALL then declare `packslip.sigstore.json` as an asset of the Release that carries the tarballs, and SHALL count that Release incomplete until the bundle is uploaded.

#### Scenario: A tracked manifest

- **WHEN** `.ctl/ver.yaml` sets `packslip: .ctl/packslip.toml`, the file is tracked, and targets `darwin-arm64` and `linux-x64` are declared for `demo` `1.2.0`
- **THEN** `verctl status --github-output` lists `demo_1.2.0_macos_arm64.tar.gz`, `demo_1.2.0_linux_x64.tar.gz` and `packslip.sigstore.json` as declared

#### Scenario: An untracked manifest

- **WHEN** `.ctl/ver.yaml` sets `packslip: .ctl/packslip.toml` and git does not track that file
- **THEN** the load fails and names the `packslip` field and the path

#### Scenario: No manifest

- **WHEN** `.ctl/ver.yaml` does not set `packslip`
- **THEN** no Release declares `packslip.sigstore.json`

### Requirement: An asset target may name its tarball

An asset target MAY set `tarball`, a file name template.
verctl SHALL render `{bin}`, `{version}`, `{os}` and `{arch}` in it, and SHALL use `{bin}_{version}_{os}_{arch}.tar.gz`, with `macos` for `darwin`, when it is unset.
Two targets that render the same name SHALL fail the load.

#### Scenario: A musl target beside a glibc one

- **WHEN** target `linux-x64` is declared with no `tarball`, and target `linux-x64-musl` sets `tarball: "{bin}_{version}_linux_x64_musl.tar.gz"`, for `demo` `1.2.0`
- **THEN** the declared tarballs are `demo_1.2.0_linux_x64.tar.gz` and `demo_1.2.0_linux_x64_musl.tar.gz`

#### Scenario: Two targets with one name

- **WHEN** two targets render `demo_1.2.0_linux_x64.tar.gz`
- **THEN** the load fails and names both targets

### Requirement: release uploads the bundle before it publishes the draft

When the Release declares `packslip.sigstore.json`, `verctl release` SHALL upload it from `VERCTL_ASSETS_DIR` with the tarballs, and SHALL publish the draft only once every declared asset, the bundle included, is uploaded.

#### Scenario: The bundle is missing

- **WHEN** `VERCTL_ASSETS_DIR` contains every tarball for `v1.2.0` and no `packslip.sigstore.json`
- **THEN** `verctl release` uploads the tarballs, leaves the draft, and warns `draft <url> lacks packslip.sigstore.json`

### Requirement: A packslip-key secret signs the packslip with a key and no log entry

The reusable workflow SHALL accept an optional secret `packslip-key`.
When it is empty, the `publish` job SHALL sign keyless as above.
When it is set and the plan names a manifest and declared tarballs, the job SHALL skip the `jdx/packslip` action and run `mise run ver release sign`, with the plan's values and the secret in `env:`.
The key-mode steps SHALL hold no `run:` script.

#### Scenario: A private repository passes the key

- **WHEN** the caller sets `packslip-key: ${{ secrets.PACKSLIP_KEY }}` and releases `demo` `1.2.0` with `packslip: .ctl/packslip.toml`
- **THEN** the `Sign the packslip` step is skipped, `Sign the packslip with the key` runs `mise run ver release sign`, and `packslip verify packslip.sigstore.json --pubkey release.pub --allow-unlogged` accepts the published bundle

#### Scenario: No key

- **WHEN** the caller passes no `packslip-key`
- **THEN** `Sign the packslip` runs as before and the two key-mode steps are skipped

#### Scenario: A verctl pin without release sign

- **WHEN** the caller sets `packslip-key` and its `ver` task pins verctl `0.8.6-rc.12`, which has no `release sign`
- **THEN** the `plan` job fails at `Require release sign for the packslip key` with `unrecognized subcommand 'sign'`, and no asset job runs

#### Scenario: A consumer installs a key-signed release

- **WHEN** a consumer's mise config sets `"packslip:github.com/<owner>/<repo>" = { version = "latest", pubkey = "<release.pub line>", allow_unlogged = true }`
- **THEN** `mise install` verifies the bundle against that key and installs the tool

### Requirement: Key mode attests the tarballs the run built

When `packslip-key` is set and the asset jobs built tarballs, the job SHALL attest `${{ runner.temp }}/assets/*.tar.gz` with `actions/attest-build-provenance` before it signs.
The packslip SHALL link the attestation of every tarball it lists by digest, the draft's tarballs included.

#### Scenario: A key-signed release

- **WHEN** the caller sets `packslip-key` and releases `demo` `1.2.0` with two tarballs built in that run
- **THEN** both tarballs have a build provenance attestation, and the bundle links each one

#### Scenario: A rerun whose tarballs are all on the draft

- **WHEN** a rerun with `packslip-key` set finds both tarballs on the draft, so `needs.assets.result` is `skipped`
- **THEN** the attest step is skipped, and the bundle links both tarballs by the digests of the files on the draft

### Requirement: An asset target may set its own prepare and build

An asset target MAY set `prepare` and `build`, which SHALL replace the shared `assets.prepare` and `assets.build` for that target alone, with the same placeholders.
A target that sets neither SHALL take the shared value, or the stock rust recipe when none is set.

#### Scenario: A musl target with its own toolchain

- **WHEN** `assets.prepare` is `[shared-prepare]`, target `linux-x64-musl` sets `prepare: [mise, run, "musl:prepare", "{triple}"]`, and target `darwin-arm64` sets none
- **THEN** `linux-x64-musl` runs its own `prepare` and `darwin-arm64` runs `shared-prepare`

#### Scenario: A mistyped key

- **WHEN** a target sets `compile: [cargo]`
- **THEN** the load fails and names `compile`

### Requirement: A prebuilt binary packs only for the triple it was built for

`verctl release asset --prebuilt-self` SHALL pack the running verctl only for a target whose triple is the one that verctl was compiled for.
For every other target it SHALL run that target's `prepare` and `build` and pack what they produce.

#### Scenario: A musl target beside a glibc build

- **WHEN** an `x86_64-unknown-linux-gnu` verctl runs `release asset linux-x64-musl --prebuilt-self`, and that target's triple is `x86_64-unknown-linux-musl`
- **THEN** the target builds with its own recipe, and its tarball does not hold the running verctl

### Requirement: packslip is a mapping of manifest, attest and pubkey

`.ctl/ver.yaml` `packslip` SHALL be a mapping with the optional keys `manifest`, `attest` and `pubkey`.
`manifest` SHALL name a tracked file that parses as a TOML table.
`attest` SHALL take `true`, `link` or `false`, and SHALL be `true` when omitted.
`pubkey` SHALL be a string with text in it, the line of the `release.pub` that `packslip keygen` wrote.

#### Scenario: The path form

- **WHEN** `.ctl/ver.yaml` sets `packslip: .ctl/packslip.toml`
- **THEN** the load fails, names `packslip`, and shows `packslip: { manifest: .ctl/packslip.toml }`

#### Scenario: An unknown mode

- **WHEN** `packslip.attest` is `maybe`
- **THEN** the load fails and names `packslip.attest` and the three values

#### Scenario: A blank public key

- **WHEN** `packslip.pubkey` is an empty string
- **THEN** the load fails and names `packslip.pubkey`

#### Scenario: No manifest

- **WHEN** `packslip` is `{}` and `assets.bin` is `demo`
- **THEN** the release.toml `release packslip` writes sets `bin = ["demo"]` and lists no resource

### Requirement: An asset target may carry packslip settings

An asset target MAY set `packslip`, a table.
verctl SHALL copy it unread into the `[[artifact]]` entry it writes for that target's tarball, and SHALL refuse a `path` key in it.

#### Scenario: A macOS minimum

- **WHEN** target `darwin-arm64` sets `packslip: { requires: { os_min: "11.0" } }` for `demo` `1.2.0`
- **THEN** the release.toml has an `[[artifact]]` entry for `demo_1.2.0_macos_arm64.tar.gz` with `requires.os_min = "11.0"`

#### Scenario: A path key

- **WHEN** a target's `packslip` table sets `path`
- **THEN** the load fails and names that target's `packslip.path`

### Requirement: Generated files are packed beside the binary

`assets.generated` MAY list entries of `path` and `run`.
For each target, verctl SHALL run `run`, with `{binary}` replaced by the path of the built or staged binary.
It SHALL write the command's standard output to `path` under the directory the tarball is cut from.

Each `path` SHALL join the files the tarball packs, in a compiled run and a `--prebuilt-self` run alike.

#### Scenario: A usage spec in a prebuilt run

- **WHEN** `assets.generated` lists `path: share/usage/{bin}.kdl` with `run: ["{binary}", "--usage-spec"]`, and `release asset linux-x64 --prebuilt-self` runs
- **THEN** the tarball contains `verctl` and `share/usage/verctl.kdl`, and the spec is the output of the staged binary

#### Scenario: A failing command

- **WHEN** a `generated` command exits non-zero
- **THEN** `release asset` fails, names the entry's `path`, and writes no tarball

### Requirement: A generated path stays inside the tarball

The load SHALL check each `assets.generated` `path` with its placeholders expanded for each target.
It SHALL refuse a `path` that is empty, absolute, ends in `/`, or contains a `..` component.

Each component SHALL use only ASCII letters, digits, `.`, `_` and `-`, so no backslash or Unicode form can name one file two ways.
No component SHALL start with `-`, which tar would read as an option.

#### Scenario: A path outside the tarball

- **WHEN** an `assets.generated` entry sets `path: ../share/x.kdl` or `path: /etc/x`
- **THEN** the load fails and names that entry's `path`

### Requirement: Generated paths name distinct files

The load SHALL compare expanded paths after removing `.` components and repeated separators, and with case folded, since macOS file systems ignore case.
It SHALL refuse a `path` that equals, contains or sits under another entry's path or a file the tarball already packs, such as the binary.

#### Scenario: A path that replaces the binary

- **WHEN** `assets.bin` is `demo` and an `assets.generated` entry sets `path: ./demo`, `path: Demo` or `path: demo/x`
- **THEN** the load fails and names that entry's `path` and the binary

### Requirement: A generated file is a regular file

verctl SHALL write each file itself, as a new regular file, and SHALL refuse a `path` whose directories include a link.
The tarball SHALL contain each generated file as a regular file.

#### Scenario: A link in the directory

- **WHEN** the build left `share` as a symlink and an `assets.generated` entry sets `path: share/usage/demo.kdl`
- **THEN** `release asset` fails, names `share`, and writes no tarball

### Requirement: release packslip signs every tarball of the Release

`verctl release packslip` SHALL download into `VERCTL_ASSETS_DIR` each declared tarball the draft has and the directory lacks, and SHALL check each against GitHub's digest.
It SHALL write a release.toml that contains the manifest and one `[[artifact]]` entry per declared tarball, with the tarball's path and its target's `packslip` table.
It SHALL add one `--provenance` link per tarball unless `attest` is `false`.

#### Scenario: A rerun after one target was uploaded

- **WHEN** the draft for `v1.2.0` has `demo_1.2.0_linux_x64.tar.gz`, and `VERCTL_ASSETS_DIR` contains only `demo_1.2.0_macos_arm64.tar.gz`
- **THEN** the directory contains both tarballs afterwards, and the release.toml has an entry for each

#### Scenario: A digest mismatch

- **WHEN** a downloaded tarball's SHA-256 differs from the digest GitHub reports
- **THEN** the verb fails, names the tarball, and runs no `packslip create`

### Requirement: The release attests by the declared mode

With `attest: true`, the `publish` job SHALL attest the tarballs this run built with `actions/attest-build-provenance` before `mise run ver release packslip`.
With `link`, each asset job SHALL attest the tarball it built, and `publish` SHALL run no attest step.
No job SHALL attest when `attest` is `false`.
The `assets` and `publish` jobs SHALL request `attestations: write` whatever the mode.

#### Scenario: Link mode in the reusable workflow

- **WHEN** `attest` is `link` and the asset jobs build two tarballs
- **THEN** each asset job attests its tarball, and the bundle links both attestations by digest

#### Scenario: A rerun whose tarballs are all on the draft

- **WHEN** `attest` is `true` and the asset jobs built nothing
- **THEN** the attest step is skipped, and the bundle links every tarball's attestation by digest

### Requirement: A hand-written workflow signs through actions/packslip

`actions/packslip` SHALL run the attest step by the declared mode and `verctl release packslip`, with every value in `env:` and no argv built in bash.
The bundle SHALL name the workflow that runs the action.

#### Scenario: A hand-written release workflow

- **WHEN** a repository's own `release.yml` runs `actions/packslip` after its asset jobs
- **THEN** `packslip verify` accepts the bundle, and its certificate names that repository's `release.yml`
