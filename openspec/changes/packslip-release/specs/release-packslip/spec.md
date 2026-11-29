## ADDED Requirements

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

### Requirement: The plan lists the tarballs already uploaded to the draft

`verctl status --github-output` SHALL output `uploaded`, the declared tarballs already uploaded to the draft Release for the asset tag, separated by spaces.
It SHALL output an empty `uploaded` when no draft exists yet.

#### Scenario: A rerun after one target was uploaded

- **WHEN** the draft for `v1.2.0` has `demo_1.2.0_linux_x64.tar.gz` uploaded and lacks `demo_1.2.0_macos_arm64.tar.gz`
- **THEN** `uploaded` is `demo_1.2.0_linux_x64.tar.gz`, and `assets` plans only `darwin-arm64`

#### Scenario: A first run

- **WHEN** no Release exists for `v1.2.0`
- **THEN** `uploaded` is empty

### Requirement: release uploads the bundle before it publishes the draft

When the Release declares `packslip.sigstore.json`, `verctl release` SHALL upload it from `VERCTL_ASSETS_DIR` with the tarballs, and SHALL publish the draft only once every declared asset, the bundle included, is uploaded.

#### Scenario: The bundle is missing

- **WHEN** `VERCTL_ASSETS_DIR` contains every tarball for `v1.2.0` and no `packslip.sigstore.json`
- **THEN** `verctl release` uploads the tarballs, leaves the draft, and warns `draft <url> lacks packslip.sigstore.json`

### Requirement: The reusable workflow signs the packslip

When the plan names a packslip manifest, the reusable workflow's `publish` job SHALL run the pinned `jdx/packslip` action, then `verctl release`.
The action SHALL cover the tarballs in `VERCTL_ASSETS_DIR` and those `uploaded` lists, with that manifest, the Release's tag and version commit, `upload: false` and `attest: true`.
The job SHALL request `attestations: write`.

#### Scenario: A release with a manifest

- **WHEN** a caller with `packslip: .ctl/packslip.toml` runs the reusable workflow for `v1.2.0`
- **THEN** the published Release contains every declared tarball and `packslip.sigstore.json`, and `packslip verify` accepts the bundle for `github.com/<owner>/<repo>`

#### Scenario: A release without a manifest

- **WHEN** the caller's `.ctl/ver.yaml` sets no `packslip`
- **THEN** the `publish` job skips the signing step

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

`verctl release asset --prebuilt <path> --prebuilt-triple <triple>` SHALL pack the file only for a target whose triple is `<triple>`.
For every other target it SHALL run that target's `prepare` and `build` and pack what they produce.
Without `--prebuilt-triple`, `--prebuilt` SHALL pack for every target.

#### Scenario: A musl target beside a glibc build

- **WHEN** `--prebuilt build/verctl --prebuilt-triple x86_64-unknown-linux-gnu` is given for target `linux-x64-musl`, whose triple is `x86_64-unknown-linux-musl`
- **THEN** the target builds with its own recipe, and its tarball does not hold `build/verctl`
