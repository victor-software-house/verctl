## ADDED Requirements

### Requirement: packslip is a mapping of manifest and attest

`.ctl/ver.yaml` `packslip` SHALL be a mapping with the optional keys `manifest` and `attest`.
`manifest` SHALL name a tracked file that parses as a TOML table.
`attest` SHALL take `true`, `link` or `false`, and SHALL be `true` when omitted.

#### Scenario: The path form

- **WHEN** `.ctl/ver.yaml` sets `packslip: .ctl/packslip.toml`
- **THEN** the load fails, names `packslip`, and shows `packslip: { manifest: .ctl/packslip.toml }`

#### Scenario: An unknown mode

- **WHEN** `packslip.attest` is `maybe`
- **THEN** the load fails and names `packslip.attest` and the three values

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

### Requirement: release packslip signs keyless or with a key

When `VERCTL_PACKSLIP_KEY` is unset, `verctl release packslip` SHALL run `packslip create` with `--sign oidc`.
When it is set, the verb SHALL pass the key as a file of mode `0600` in a temporary directory it removes on every return path, with `--key` and `--no-log`.

#### Scenario: Keyless

- **WHEN** the verb runs with no `VERCTL_PACKSLIP_KEY`
- **THEN** the argv contains `--sign oidc` and neither `--key` nor `--no-log`

#### Scenario: A key

- **WHEN** the verb runs with `VERCTL_PACKSLIP_KEY` set
- **THEN** the argv contains `--key <file>` and `--no-log`, and the file is gone after the run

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

## REMOVED Requirements

### Requirement: The plan lists the tarballs already uploaded to the draft

**Reason**: `release packslip` finds the draft's tarballs itself.
**Migration**: none; the output had no reader besides the signing steps.

### Requirement: The reusable workflow signs the packslip

**Reason**: the `jdx/packslip` action cannot read tarballs at the paths a per-target entry names, so `release packslip` signs in both modes.
**Migration**: none in the caller; the reusable workflow changes its own steps.
