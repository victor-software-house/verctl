## ADDED Requirements

### Requirement: A package asset tarball packs the listed files

When `assets` declares `dir` and `files`, `verctl assets --build <id>` SHALL run `prepare` and `build`, then write `tar czf <asset> -C <dir> <files…>` at the repository root, with `{bin}`, `{version}`, `{id}`, `{os}`, `{arch}`, and `{triple}` replaced in `dir` and each file.
It SHALL fail naming the path when a listed file is missing after the build.

#### Scenario: Four files from the triple's directory

- **WHEN** `assets` declares `dir: out/{triple}`, `files: [demo, demod, "demod@.service", LICENSE]`, and target `linux-x64`, and the four files exist under `out/x86_64-unknown-linux-gnu`
- **THEN** `verctl assets --build linux-x64` writes `demo_1.2.3_linux_x64.tar.gz` whose entries are `demo`, `demod`, `demod@.service`, and `LICENSE`

#### Scenario: A listed file is missing

- **WHEN** `demod@.service` is absent after the build
- **THEN** `verctl assets --build linux-x64` fails with a message that names `demod@.service` as missing after the build

### Requirement: The listed files are validated at load

The load SHALL fail in any of these cases:

- `assets.dir` is set without a non-empty `assets.files`, and a target declares no `files` of its own;
- `assets.files` is set without `assets.dir`;
- `assets.binary` is set beside either;
- `dir` or a `files` entry leaves the repository.

#### Scenario: Binary beside files

- **WHEN** `assets` declares `binary: out/{bin}`, `dir: out`, and `files: [demo]`
- **THEN** loading `.ctl/ver.yaml` fails with a message that names the fix: list the binary in `files`

### Requirement: Without listed files a tarball contains the one binary

When `assets` declares neither `dir` nor `files`, `verctl assets --build <id>` SHALL pack only `bin` from the directory containing `binary`, as before.

#### Scenario: Stock recipe

- **WHEN** `assets` declares `binary: out/{bin}` and target `linux-x64`
- **THEN** the tarball's only entry is `demo`
