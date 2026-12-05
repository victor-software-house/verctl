# verctl

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/banner-dark.svg">
  <img src="docs/banner.svg" alt="verctl: Version PRs from Changesets-format fragments. Any stack.">
</picture>

It reads `.changeset/*.md`, bumps declared version files, writes changelogs, and opens or updates one Version PR.

It is not `@changesets/cli`, not Knope, and not a forkctl verb.

```sh
mise run ver status
mise run ver check
mise run ver check versions
mise run ver check registry
mise run ver version
mise run ver version --pr
mise run ver release
```

## Setup

```toml
min_version = "2026.7.7"

[settings]
experimental = true
lockfile = true

[task_config]
includes = [
  "git::https://github.com/victor-software-house/verctl.git//tasks/ver?ref=<tag>",
]
```

```sh
mise run ver status
mise run ver check
mise run ver release --dry-run
```

## Output

Every command returns one typed report.  
Pretty, `--color never`, and `--format json` render the same data.  
JSON and human errors share that report contract; every error goes to stderr and stdout stays empty after a failed run.  
`--quiet` suppresses only successful human output.  
JSON is never coloured, whatever `CLICOLOR_FORCE` or `FORCE_COLOR` are set to, and a parse error under `--format json` is a JSON error even when the bad argument comes first.

## Fragments

Same file shape as Changesets.  
YAML fence.  
Quoted or unquoted keys.

```md
---
forkctl: patch
"@scope/pkg": patch
---

Restore mise.toml when later patches unapply.
```

Allowed bumps: `major`, `minor`, `patch`, `patch!`, `none`.  
`patch!` is a patch that breaks the API on purpose: `verctl semver` skips the package for that release, and the changelog lists the entry under `### Breaking`.

An optional `verctl:group` key, `added`, `changed`, or `fixed`, files the entry under that heading.  
A section where no fragment names a group stays a flat list.  
Once one does, the section gets `### Added`, `### Changed`, and `### Fixed` headings, and an ungrouped fragment goes under `### Changed`.

A new package starts at `0.0.0`, and its first fragment is a `patch`, so its first release is `0.0.1`.  
Moving to `0.1.0` or `1.0.0` is a separate operator decision.  
`version` and `check` refuse a `minor` or `major` fragment on a package at `0.0.0`, including its pre-releases and builds.  
To open at `0.1.0` on purpose, set `first_minor: true` on the package in `.config/ver.toml`.

`release` and `status` leave a package at `0.0.0` out, so a repo can adopt the release workflow before its first release.  
A standalone crates.io package at `0.0.0` joins the plan when crates.io lists that version and its tag is missing, or when `--new` allows the crate and crates.io lacks it.  
A crate crates.io lacks first publishes through `verctl release --new`, at the version the default branch has, which is `0.0.0` for a standalone package.  
`check registry` fails a standalone package that crates.io lacks at any other version, and a workspace member is exempt.

## Release candidates

Set `prerelease: rc` on a package to release candidates: each Version PR then writes a version such as `0.8.2-rc.1`, then `0.8.2-rc.2`.  
A candidate reaches crates.io, npm and GitHub as a prerelease, so only a consumer who names its exact version receives it.  
Remove the key, and the next Version PR writes `0.8.2`, whose CHANGELOG section lists every change the candidates carried.

## Changelog

Built-in templates compile with [Askama](https://crates.io/crates/askama) from [`crates/core/templates/`](crates/core/templates/), and custom repository overrides render with [minijinja](https://crates.io/crates/minijinja):

- [`crates/core/templates/changelog-entry.md.jinja`](crates/core/templates/changelog-entry.md.jinja)
- [`crates/core/templates/dependency-changelog.md.jinja`](crates/core/templates/dependency-changelog.md.jinja)
- [`crates/core/templates/changelog-section.md.jinja`](crates/core/templates/changelog-section.md.jinja)
- [`crates/core/templates/version-pr.md.jinja`](crates/core/templates/version-pr.md.jinja)
- [`crates/core/templates/github-release.md.jinja`](crates/core/templates/github-release.md.jinja)
- [`crates/core/templates/step-summary.md.jinja`](crates/core/templates/step-summary.md.jinja)

Default release line:

```text
PR                - Summary ([#12](https://github.com/org/repo/pull/12)).
Outside + PR      - Summary ([#12](https://github.com/org/repo/pull/12) by [@ext](https://github.com/ext)).
Commit only       - Summary ([`96fb0bc`](https://github.com/org/repo/commit/96fb0bc)).
No link           - Summary.
```

An entry ends with a single period.  
A summary that already ends with one loses it before the reference: `Summary.` with a pull request renders `- Summary ([#12](…)).`.

No extra thanks line.  
If a PR exists, the SHA is omitted.

The pull request is the trailing `(#N)` in the subject of the commit that added the fragment.  
GitHub's squash merge writes that `(#N)`.  
Without one, the entry links the commit.

Release notes credit no maintainer: list maintainers and the Apps that open pull requests in `changelog.internal_authors`.  
With a token, a byline needs a login outside that list, a person rather than a bot, and a pull request from a fork.

## Version files

`verctl version` applies fragment bumps through **drivers**.  
Local writes are the default.  
`version --pr` is the Version PR, the Action happy path; it uses `GITHUB_TOKEN` instead of the `gh` account.  
`version --dry-run` / `--preview` prints the plan and writes nothing.  
`version --pr --preview` also shows consumed fragments and open vs update.

Cargo, npm, `pyproject.toml`, `go.mod`, and `VERSION` are stock drivers, which share one code path with declared drivers.  
A `go.mod` keeps its version as `// vX.Y.Z` on its `module` line.  
The version is the only content of a `VERSION` file, and a missing one reads as `0.0.0` until `version` writes it.  
`marker: true` versions any file on its one `# version: X.Y.Z` line.  
Each `pyproject.toml` package names its `publisher`, or `none`: verctl has no stock Python publisher.

A repo's declarations live in `.config/ver.toml`, or another supported format with the same stem (`.config/ver.yaml`, `.config/ver.yml`, `.config/ver.jsonc`, `.config/ver.json`).  
verctl discovers the single `ver.*` file in `.config/` when `-c` is omitted and fails when two formats exist side by side.  
`.config/` is the directory every ctl CLI shares, so a repo root gains one entry however many of them it uses.

```yaml
drivers:
  cargo:
    format: toml
    keys: [workspace.package.version, package.version]
    # after is optional. If omitted, verctl looks at lockfiles /
    # packageManager (bun, pnpm, yarn, npm), Cargo.lock, and uv.lock.

  npm:
    format: json
    keys: [version]
    # after: mise run install           # overrides detection

packages:
  - name: verctl
    path: Cargo.toml
    # driver: cargo   # inferred from the file name

  - name: templates
    path: VERSION
    # driver: version  # inferred; releases on GitHub only

  - name: other
    path: release.txt
    read: ver-read-version              # mise run ver-read-version
    write: [printenv, VERCTL_VERSION]
```

A string is a **mise task**, and a list is execvp (no shell).  
Stdin is the file.  
Write drivers also get `VERCTL_VERSION`.  
Stdout is the version (read) or the new file (write).

`version` runs `after` once the versions are written.  
A detected lockfile refresh runs beside its lockfile.  
A declared `after` runs where verctl runs, split on spaces and without a shell.  
The report's `after` lists each command it ran.

`0.x` rejects a `major` fragment.

## Runners

Which machines run the work is configuration.  
A **machine** is declared once under `runners`; the jobs that run on it name it.

```yaml
# One machine. `labels` is how GitHub finds it: every label at once, so this
# is a single machine carrying three labels, not three machines.
runners:
  big:
    labels: [self-hosted, linux, x64]

# One validation job per entry. Naming two machines gives two checks,
# `verify (big)` and `verify (ns)`. Omit `ci` for one `verify` on ubuntu-26.04.
ci:
  verify:
    runners: [big]

# One build target per entry: the name is the job, the tarball, and the
# platform. One tarball is one machine, so `runner` is not a list.
assets:
  darwin-arm64: {}
  linux-x64:
    runner: big
```

| section | one entry is | its name is | with no `runners` / `runner` |
|:--|:--|:--|:--|
| `runners` | one machine | how jobs refer to it | — |
| `ci` | a job that validates a PR or a push | the check name | `ubuntu-26.04` |
| `assets` | a release build job and its tarball | the check name, the `release asset` argument, part of the filename | the built-in record for that name |

Two sections take runners and no others, because of what config is for here:

> **verctl decides how many jobs there are. Your workflow file decides where a
> fixed job runs.**

To declare N jobs, a static workflow has to contain N, and only the repo's config contains it.  
That fan-out is what `ci` and `assets` buy; the machine rides along on it.  
No other job's machine is a config key.  
The release workflow's `plan`, `publish`, and `propose` jobs run on its `runner` input, a JSON label list that defaults to `["ubuntu-26.04"]`.

A CI `plan` job's `runs-on` is one literal in a workflow you own and already copied from `examples/`:

```yaml
  plan:
    runs-on: [self-hosted, linux, x64]   # yours to edit; no declaration needed
```

So a repo with no hosted runners at all is already served: edit those literals and declare `ci` / `assets`.  
`plan` could not read its machine from config anyway: `runs-on` resolves before the job exists, and `plan` is the job that reads the declarations.

Names sort alphabetically, not in file order, so a `verify` job written above an `audit` job still plans `audit` first.  
Checks are independent, so the order is display only.

Only `labels` reaches GitHub.  
A runner **name** is a name in the file.  
It resolves against `runners`, or fails there and lists what is declared.  
So a label can never pass itself off as a machine, and verctl never invents a label.

A label GitHub does not know queues the way any wrong label queues.  
verctl has no record of which machines carry which labels, so it passes them through.

Built-in target records, so a public repo needs no config to stay on free hosted minutes:

| name | labels | `os` | `arch` | `triple` | default archive |
|:--|:--|:--|:--|:--|:--|
| `darwin-arm64` | `["xcode-27"]` | `darwin` | `arm64` | `aarch64-apple-darwin` | `{bin}_{version}_macos_arm64.tar.gz` |
| `linux-x64` | `["ubuntu-26.04"]` | `linux` | `x64` | `x86_64-unknown-linux-gnu` | `{bin}_{version}_linux_x64.tar.gz` |
| `linux-arm64` | `["ubuntu-26.04-arm"]` | `linux` | `arm64` | `aarch64-unknown-linux-gnu` | `{bin}_{version}_linux_arm64.tar.gz` |
| `linux-x64-musl` | `["ubuntu-26.04"]` | `linux` | `x64` | `x86_64-unknown-linux-musl` | `{bin}_{version}_linux_x64_musl.tar.gz` |
| `linux-arm64-musl` | `["ubuntu-26.04-arm"]` | `linux` | `arm64` | `aarch64-unknown-linux-musl` | `{bin}_{version}_linux_arm64_musl.tar.gz` |

`xcode-27` is the macOS 27 image, a public preview on GitHub until a GA `macos-27` label exists.  

Each field is a default the repo overrides one at a time: naming a `runner` moves the machine and leaves the platform alone.  
verctl has no record for a name outside that set, so the entry must describe the whole platform.  
`runner`, `os`, `arch`, and `triple` are all required there.  
A partial record is an error, which stops a build against an empty target triple.

`os: darwin` renders as `macos` in the filename; that is the only rename.  
`triple` stays its own field because the machine and what it builds need not match: an x64 linux runner can build `aarch64-unknown-linux-gnu`.

`ci` is exactly as trusted as `.github/workflows/ci.yml`.  
For a `pull_request` event both come from the pull request's own tree.  
So a fork PR that can declare a label could equally have written that label into the workflow file.

Neither is a reason to expose a self-hosted runner group to a public repository.  
Keep `allows_public_repositories=false` there and keep fork-PR approval on.  
In a repo where that is not true, read declared labels as untrusted input.

`verctl ci` and `verctl status` print what resolved, so a default is visible output rather than an assumption.  
With `--github-output`, both also write a matrix: GitHub needs `runs-on` before a job exists, so a small `plan` job emits the labels and the real jobs consume them ([`examples/workflows/ci.yml`](examples/workflows/ci.yml)).

## Asset contents

An `assets` tarball contains the one `binary`, default `target/{triple}/release/{bin}`, packed as `bin`.  
A release that ships more, such as a daemon beside its client, a service unit, or a licence, lists it instead:

```yaml
assets:
  dir: target/{triple}/release
  files: [demo, demod, "demod@.service", LICENSE]
  linux-x64: {}
```

`verctl release asset <id>` runs the build, checks that each listed path exists under `dir`, then packs `tar czf <asset> -C <dir> <files>`.  
`dir` and `files` take the placeholders `binary` takes, come together, and replace `binary`, which may not be set beside them.  
A file the build does not write, such as a licence, is copied into `dir` by the build command.

`verctl release asset <id> --prebuilt-self` (`VERCTL_PREBUILT_SELF`) packs the running verctl as `bin` and skips `prepare` and `build`, when the target's `triple` is the one that verctl was compiled for.  
A target of another triple builds as usual, so a glibc build never ships in a musl tarball.  
It refuses a release of another version than the running verctl's, and a target with `dir` and `files`.  
It does not combine with `--vendored`.  
verctl's own release uses it to pack the build its run made once per platform.

A target that ships other files, such as a tool built only on Linux, lists its own `files`.  
They replace the shared list for that target alone:

```yaml
assets:
  dir: target/{triple}/release
  files: [demo, demo-bench]
  darwin-arm64:
    files: [demo]
  linux-x64: {}
```

A target without `files` packs the shared list.  
A target's `files` needs `dir`, may not be empty, and may not be set beside `binary`.  
When every target lists its own, the shared `files` may be left out.

The reusable `.github/workflows/release.yml` workflow provisions the musl C toolchain on Linux `-musl` legs through `victor-software-house/actions/musl-tools` before calling `verctl release asset`.
A target that needs another toolchain sets its own `prepare` and `build`.
Each replaces the shared value for that target alone, with the same placeholders, and a target without one takes the shared value, or the stock rust recipe when none is set.
A target's own `build` drops the stock `prepare`, as the shared `build` does.

```yaml
assets:
  linux-x64: {}
  linux-x64-musl: {}
```

`assets.generated` lists files that `verctl release asset` writes from a command's output and packs beside the binary.  
A usage spec or a man page the built binary prints is the usual case, because mise installs a man page only from a file in the tarball:

```yaml
assets:
  generated:
    - path: share/usage/{bin}.kdl
      run: ["{binary}", --usage-spec]
  linux-x64: {}
```

`run` uses no shell, and `{binary}` is the binary the target built, or the one `--prebuilt-self` staged, so both kinds of run pack the same files.  
`path` is relative to the directory the tarball is cut from, and takes `{bin}`, `{id}`, `{os}`, `{arch}`, and `{triple}`.  
verctl checks each path for each target when it loads the config.  
A path may not be empty or absolute, end in `/`, or contain a `..` component.  
Each component uses only ASCII letters, digits, `.`, `_`, and `-`, so no spelling names one file two ways.  
A path may not equal, contain, or sit under another path or a file the tarball packs, such as the binary, compared without `.` components and with case folded.  
verctl writes each file as a new regular file, and refuses a path whose directory is a link.  
A command that fails fails `release asset` by its `path`, and no tarball is written.

## Tarball names and the packslip

A target's tarball is `{bin}_{version}_{os}_{arch}.tar.gz`, with `macos` for `darwin`, or `{bin}_{version}_{os}_{arch}_musl.tar.gz` when its `triple` ends in `-musl` (and `{bin}_{version}_{os}_{arch}_musl.zip` for `format: zip`).  
A target sets `tarball` to name its own, with `{bin}`, `{version}`, `{os}`, and `{arch}`, so custom targets for one os and arch do not write one file.  
The name ends in `.tar.gz`, and two targets that render the same name fail the load, naming both.

```yaml
assets:
  linux-x64: {}
  linux-x64-musl:
    runner: x64
    os: linux
    arch: x64
    triple: x86_64-unknown-linux-musl
    tarball: "{bin}_{version}_linux_x64_musl.tar.gz"
```

Set `format` to `zip` or `raw` when a target ships a zip archive or one existing file such as an installer.  
Use `name` to override the uploaded file name for any format, with `{bin}`, `{version}`, `{os}`, `{arch}`, and `{id}`.  
A `raw` target sets `file` inside the repository and stages that file without `tar`.  
Set `external: true` when a separate job builds and signs the asset: verctl omits it from the `assets` build matrix while keeping it in `declared` and Release completeness checks.  
Release uploads set `Content-Type` from the asset filename suffix, and the reusable `release.yml` workflow exposes `released`, `tag`, and `version` outputs for downstream jobs.

`packslip` is a mapping of three optional keys.  
`manifest` names a committed [packslip release.toml](https://packslip.dev/docs/release-toml/): the executables and the resources, such as completions, a usage spec, and a skill, that ship beside them.  
With `packslip` set, the Release that carries the tarballs also carries `packslip.sigstore.json`, which the reusable workflow signs with its own identity, so mise's `packslip:` backend installs, locks, and completes the tool.

```yaml
packslip:
  manifest: .config/packslip.toml
  attest: true
  pubkey: <release.pub line>
```

The load fails when git does not track the manifest or it is not a TOML table.  
verctl does not read its keys: packslip validates the file when it signs.  
Without `manifest`, the packslip lists `assets.bin` and no resource.  
The older form `packslip: .config/packslip.toml` is refused with the mapping to write.  
Until the bundle is uploaded the Release is incomplete, so a draft without it stays a draft and a rerun finishes it.  
`verctl status --github-output` writes `packslip` (the manifest path, empty when none), `packslip-attest` (the mode, empty when `packslip` is unset), `version`, `commit`, and `verctl-version` (the version of the verctl that ran).

`attest` is `true`, `link`, or `false`, and `true` when omitted.  
With `true`, the `publish` job attests this run's tarballs with `actions/attest-build-provenance` before it signs.  
With `link`, each asset job attests its own tarball, and `publish` attests nothing.  
With `false`, nothing is attested and the packslip links no attestation.  
A tarball already on the draft was attested by the run that uploaded it, and the packslip links its attestation by digest.  
mise refuses a release without provenance once it has installed one with it, so choose `false` before the first release.

packslip takes a host minimum, such as `os_min` or `glibc_min`, per artifact, by a file name that changes every version.  
A target sets `packslip`, a table that verctl copies unread into that target's `[[artifact]]` entry, with the tarball's path added:

```yaml
assets:
  darwin-arm64:
    packslip:
      requires: { os_min: "11.0" }
```

packslip validates every key in the table, so a key packslip adds later needs no verctl code, and the load refuses only a `path` key, which verctl writes.  
packslip drops an unknown key inside `requires` without an error, so read each minimum back from the signed bundle.

`pubkey` is the line of the `release.pub` that `packslip keygen` wrote, and only a release signed with a key needs it.  
Keyless signing ignores it, and the load fails when it has no text.  

`verctl release packslip` signs the packslip, keyless or with a key.  
It downloads each declared tarball that the draft has and `--assets-dir` lacks, and checks each against the digest GitHub reports.  
It writes a `release.toml` of the manifest and one `[[artifact]]` entry per tarball, then runs `packslip create`, which writes `packslip.sigstore.json` into `--assets-dir`.  
Each tarball gets a `--provenance` link to its GitHub attestation, unless `attest` is `false`.  
It then runs `packslip verify` on the bundle and fails naming the target and key when the signed statement lacks a `requires` key that a target's `packslip` table sets.  
A keyless bundle must come from the job's issuer and the repository, and a key-signed one must match `pubkey` and may lack a log entry.  
`--manifest`, `--tag`, `--release-version`, `--commit`, `--attest`, and `--assets-dir` read the `VERCTL_*` variables the workflow sets, and `--manifest` and `--attest` default to the config's values.

`verctl release` uploads `packslip.sigstore.json` from `--assets-dir` with the tarballs.  
When the bundle is not there, it uploads the tarballs, leaves the draft, and warns `draft <url> lacks packslip.sigstore.json`.

A hand-written release workflow signs with `actions/packslip`, which runs the attest step for `attest: true` and then `verctl release packslip`, with every value in `env:`:

```yaml
- uses: victor-software-house/verctl/actions/packslip@<sha> # vX.Y.Z
  with:
    manifest: ${{ needs.plan.outputs.packslip }}
    attest: ${{ needs.plan.outputs.packslip-attest }}
    tag: ${{ needs.plan.outputs.tag }}
    release-version: ${{ needs.plan.outputs.version }}
    commit: ${{ needs.plan.outputs.commit }}
    assets-dir: ${{ runner.temp }}/assets
```

The job needs `id-token: write` and `attestations: write`.  
The bundle's certificate names the workflow that runs the action.

### A key-signed packslip for a private repository

Keyless signing writes the organization, repository, workflow, and tag to the public Sigstore log.  
A private repository can sign with a key instead, which records no log entry.  
Run `packslip keygen --out release.key` and store the text of `release.key` as a secret, then pass it as `packslip-key`.  
With the secret set, `mise run ver release packslip` signs with `packslip create --key --no-log` in place of `--sign oidc`.  
For a private repository, the attestations use GitHub's private Sigstore instance, an Enterprise Cloud feature.  
Without the secret the job signs keyless.

Signing needs two things on the caller's side:

1. a verctl pin and `ver` task include at a release that has `release packslip`;
2. a fresh `mise lock`, because the served `ver` task installs packslip through mise's `packslip:` backend, and a locked config installs only what its lock lists.

`verctl release packslip` reads the key text from `VERCTL_PACKSLIP_KEY` alone and writes it to a `0600` file in a temporary directory that it removes when it returns.  
A key of only whitespace fails the run, because it would sign keyless.  
A key without `packslip.pubkey` in `.config/ver.toml` fails the run before any request to GitHub, because packslip cannot derive the public key from the secret one.

```yaml
jobs:
  release:
    uses: victor-software-house/verctl/.github/workflows/release.yml@<sha> # vX.Y.Z
    secrets:
      packslip-key: ${{ secrets.PACKSLIP_KEY }}
```

A consumer's mise config pins the public key, the line of `release.pub` that `keygen` wrote, and accepts the missing log entry:

```toml
[tools]
"packslip:github.com/<owner>/<repo>" = { version = "latest", pubkey = "<release.pub line>", allow_unlogged = true }
```

## Vendored assets

A repository can build someone else's library from a pinned upstream release.  
It can then publish the result as Release assets, so mise installs it as a `github:` tool.  
The set carries the upstream version; fragments never bump it and `release` never reads it.  
A config that vendors may declare no packages.

```yaml
vendored:
  libexample:
    version: 1.4.0
    build: [mise, run, "libexample:build", "{id}"]
    dir: build/libexample/{id}
    files: [lib/libexample.a, include, LICENSE]
    notes: vendor/libexample.md
    targets:
      linux-x64:
        runner: ns
      macos-arm64:
        runner: macos
```

| key | means | when omitted |
|:--|:--|:--|
| `version` | the upstream version, `{version}` | required |
| `tag` | the Release tag, with `{name}` and `{version}` | `{name}-{version}` |
| `archive` | the archive name, with `{name}`, `{version}`, and `{id}` | `{name}-{version}-{id}.tar.gz` |
| `build` | an argv run once per target, with the same placeholders | nothing runs; an earlier step built |
| `dir` | the directory the files are packed from | required |
| `files` | paths under `dir`, each kept at its place; a directory is packed whole | required |
| `notes` | a file whose text is the Release body | an empty body |
| `targets` | one entry per platform, `{id}`, each naming one `runner` | required |

`verctl status --vendored libexample --github-output "$GITHUB_OUTPUT"` plans the set and writes the same `has_assets`, `tag`, and `matrix` outputs as the packages' assets.  
In the build job:

```yaml
      - env:
          GITHUB_TOKEN: ${{ github.token }}
          VERCTL_VENDORED: libexample
          VERCTL_TARGET: ${{ matrix.id }}
        run: mise run ver release asset
```

`release asset` builds the archive, then creates the Release at `HEAD` when it is missing, never marked latest, and attaches the archive and `<archive>.sha256`.  
The digest in that file is the one GitHub reports for the stored archive.  
So a rerun whose build output differs in any byte still publishes a checksum that matches.

An asset the Release already has is reported as `already`.  
To replace an archive, delete it and its `.sha256` together.  
`--dry-run` builds the archive and uploads nothing.

## Release workflow

A repository releases through one thin caller of verctl's reusable workflow ([`examples/workflows/release.yml`](examples/workflows/release.yml)).  
It triggers on push to the default branch and on `workflow_dispatch`, and runs one flow:

1. `plan` runs `verctl status --github-output`, which lists every version HEAD has whose release is incomplete.
2. `assets` runs `verctl release asset`, which builds each tarball the draft Release lacks and uploads nothing.
3. `publish` runs `verctl release --assets-dir`, which uploads the tarballs to the draft, publishes to the registries, and publishes the draft last, which creates the tag.
4. `propose` opens or updates the Version PR.

No job waits for docs.rs, which builds every crates.io release on its own; a repository checks its docs build in pull request CI.

Every job is safe to rerun.  
A run with nothing pending reports `nothing to release`.  
Every input is optional and defaults to verctl's, so a caller passes only what differs.  
Steps set `env:` and run `mise run ver <verb>`, so the caller serves the `ver` task and pins verctl in its mise config.  
`plan` alone checks that the pinned verctl is 0.8.6-rc.14 or later.  
Every job loads the mise profiles `mise-env` names, so a repository keeps tools that only its own tasks need in a profile `mise-env` leaves out.

`verctl --min-version <VERSION>` fails any command before it runs when that verctl is older than `<VERSION>` in semver order, where a candidate orders below its stable release.

Every job requests `id-token: write`, so the caller grants it.  
The publish job uses it for crates.io trusted publishing.  
Every job uses it to download tools through the release mirror of `victor-software-house/actions/mise`.  
A job without the grant downloads from GitHub and logs a notice.

The `plan` job needs `contents: write`, as `publish` and `propose` do.  
GitHub lists a draft Release only to a token with push access, and without it `plan` cannot see a draft.  
A caller grants `contents: write` to the whole called workflow.

The `assets` and `publish` jobs request `attestations: write`, so every caller grants it too, whether or not it sets `packslip`.  
GitHub checks a called job's permissions when the run starts, so a caller that moves its pin to a release with the signing step adds the grant in the same change.

Every Release starts as a draft with no tag, and the tag appears only when the draft is published, after every registry upload.  
So a failed upload leaves no tag, and a rerun resumes: the registries skip every version they list, and the draft keeps its tarballs.  
`status` reports such a release as partially published, with the cause the failed run recorded in the draft.  
The tarballs go on the draft first, so it works with GitHub immutable Releases, which take no asset once published.  
`--skip-assets` declares no asset, and publishes a draft found without its assets.  
A hand-written workflow builds each tarball with `actions/asset`, hands them to its release job, and runs `actions/publish` there with `assets-dir`.

crates.io releases in CI use OIDC trusted publishing automatically whenever `plan` writes `crates-io=true`, and never use a static `registry-token` secret.
New crates are created locally with `verctl release bootstrap`; CI stages built assets into the mutable draft Release with `VERCTL_STAGE_MISSING: "true"` and exits zero awaiting bootstrap.

For a non-crates.io registry without OIDC, store its static token in a GitHub environment that admits only the default branch, opt in with `allow-static-registry-token: true`, pass `environment: <name>`, and map the secret as `registry-token: ${{ secrets.PRIVATE_REGISTRY_TOKEN }}`.
Only the `publish` job runs in the environment, and it receives the environment's value.

The workflow reads no secret by a computed name, so a caller never passes `secrets: inherit`.
The App secrets stay in the same `secrets:` map.
`registry-token-env` names only the variable the publisher reads the token from (`CARGO_REGISTRY_TOKEN` by default).
`release.yml` fails before any upload if `secrets.registry-token` is set on a crates.io repository or without `allow-static-registry-token: true`.

The publish step sets `VERCTL_TRUSTED_PUBLISHING_TOKEN` from OIDC when `crates-io=true` (with `continue-on-error: true` so all-new crates can still stage), forwards `VERCTL_ALLOW_STATIC_REGISTRY_TOKEN` from `inputs.allow-static-registry-token`, and forwards `VERCTL_REGISTRY_TOKEN` from `secrets.registry-token`.
`verctl release` enforces all CI token rules before any upload: it refuses `VERCTL_REGISTRY_TOKEN` for crates.io uploads in CI, refuses `VERCTL_REGISTRY_TOKEN` for non-crates.io registries in CI unless `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN=true`) is set, and refuses `--new` and `bootstrap` in CI.
It fails when both tokens are set unless `--new` runs locally, and gives the active token to each publisher and its registry `query` under `--registry-token-env` (`VERCTL_REGISTRY_TOKEN_ENV`).
No other command it starts gets either variable, or `VERCTL_OWNER_TOKEN`.

To migrate from `version-pr.yml` and `publish.yml`, do it in one pull request:

1. Add the caller as `.github/workflows/release.yml`.
2. Delete both old workflows.
3. Close the open `version-packages` pull request and delete that branch.

The first push after the merge opens the Version PR from `verctl/release/<base>`.

Every job checks out the commit that started the run, so a release pending before the adoption releases from the first run after it.  
A version HEAD's manifests do not contain stays unreleased.

GitHub refuses a Release at a commit whose `.github/workflows` differs from the default branch unless the token has `workflows: write`, which `GITHUB_TOKEN` cannot.  
`release` refuses a HEAD whose `.github/workflows` differs from the default branch tip, so its draft is created where that refusal cannot happen.

## Actions

These replace `changesets/action`.  
They are **GitHub Actions**, with no GitHub App.  
The runner already has `git` and `GITHUB_TOKEN`.  
PRs are opened with octocrab.  
Eligible Version PR commits are authored as GitHub-Verified commits through GraphQL `createCommitOnBranch`.  
Mode-changing executables and symlinks push natively over Git Smart HTTP `git-receive-pack` using `gix` and `reqwest`, without calling `git`.  
There is no local token setup.

| Action | Role |
|:--|:--|
| [`actions/version-pr`](actions/version-pr/action.yml) | Open or update the Version PR |
| [`actions/publish`](actions/publish/action.yml) | Run after that PR merges |
| [`actions/asset`](actions/asset/action.yml) | Build one native target's tarball for the release job |
| [`actions/packslip`](actions/packslip/action.yml) | Sign the packslip after the asset jobs, before `actions/publish` |

For a hand-written workflow, use these actions; most repositories call the reusable workflow instead.

The Version PR comes from `verctl/release/<base>`, one per base branch.  
`version` also rewrites any explicit dependency requirement in another declared `Cargo.toml` or `package.json` that a bumped workspace package leaves out of range.  
It patch-bumps that dependent and lists the update under `- Updated dependencies:` in its CHANGELOG.md.  
`check versions` fails it when it changes anything the version step does not write from the merge-base.  
That covers a source file, a manifest key no pin names, and a lockfile entry other than a workspace version the plan moves.

Any other pull request fails when it adds a CHANGELOG section for a version.  
It also fails when it changes whether a package publishes without a fragment that bumps it.  
verctl never merges the Version PR or enables auto-merge on it: a release starts only when a person merges it.

Mise owns tools.  
Publish uses crates.io OIDC trusted publishing (or an explicit `allow-static-registry-token: true` secret for non-crates.io registries) and the workflow's `GITHUB_TOKEN`, with no personal access token.
The publisher reads the token as `CARGO_REGISTRY_TOKEN` for crates.io.

A package with `publisher: none` is released on GitHub only: `release` creates its tag and Release, and `release asset` its tarballs, with no registry upload.  
A manifest that opts out of publishing needs no `publisher: none`: a `Cargo.toml` with `publish = false` or `[]`, or a `package.json` with `"private": true`.

`publish` on a package has options of its publisher.  
`publish: {verify: false}` makes cargo upload with `--no-verify`, for a crate CI already packs on every commit to the default branch, and keeps the crates.io check.  
Top-level `publish.before` and `publish.after` run repository-owned argv hooks before drafts/uploads and once after every package publishes (before finalizing tags), passing the resolved `{ name, version, path, publisher }` array in `VERCTL_PUBLISH_PACKAGES` with credentials stripped.

`check [CHECK]...` runs each check it names once, from `fragments`, `served`, `versions`, `registry` and `trust`.  
Bare `check` runs `fragments` and `served`, which need only the checkout, and `--all` (`-a`) runs every check.

`check registry` proves, with no token, that each crates.io crate the default branch has exists, lists every login the top-level or per-package `owners` names, and enforces crates.io `trustpub_only` unless `trusted_publishing_only: false` opts out.
`check trust` reads an owner's token from `VERCTL_OWNER_TOKEN` and proves that a trusted publisher entry names this repository and `release_workflow` (`release.yml` when omitted), and that `trustpub_only` is enabled unless opted out.

`check registry` also runs the release gate while the default branch has a version whose release is incomplete.  
On a `pull_request`, `pull_request_target`, or `merge_group` event it fails, naming each pending `<name>@<version>`, and needs `GITHUB_TOKEN`.  
Elsewhere the pending release is a notice.  
Before it decides, it waits for a running `release_workflow` run at the default branch's tip, up to `--release-wait` seconds (`VERCTL_RELEASE_WAIT`, 1800 when omitted).  
A pull request labelled `verctl: repair-release` passes the gate when it changes only release/CI plumbing (no fragments, manifests, lockfiles, changelogs, or source files).  
A pull request labelled `verctl: bypass-gate` bypasses the gate and no other proof, for a release that can never complete.  
`release` and `release --dry-run` run `registry` without the gate.

`status` names the enforcement level from the default branch's rules: `merge queue`, `rulesets without a queue`, or `neither`, where the gate is reported and not enforced.  
A branch with no `required_status_checks` rule is `neither`, whatever other rules apply, because nothing makes `check registry` required.  
With a merge queue, require the job that runs `check registry` on the merge-group commit.  
With rulesets and no queue, require it on every pull request, up to date with the default branch.  
With neither, run `check versions registry` on the Version PR, updated to the default branch's tip, before merging it.

`verctl release --new` (`VERCTL_NEW`) lets a release create each crate crates.io lacks with `VERCTL_REGISTRY_TOKEN`, which it requires, at the version the default branch has.  
It is the release, with its proofs, its draft Release and its tag, and `release --dry-run --new` plans the same and needs `GITHUB_TOKEN` and no registry token, with a notice naming `VERCTL_REGISTRY_TOKEN` when it is unset.  
`verctl release bootstrap [CRATE]...` is `release --new` then `release trust` for each crate that run created, including enabling `trustpub_only` on those new crates unless `trusted_publishing_only: false` or `--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) opts out.
It takes every option `release` takes, needs `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN` before any write, and with crate names creates only those crates.  
`verctl release trust [CRATE]...` adds this repository's entry to each crate that has none, enables `trustpub_only` unless opted out, never edits another entry, and with `--dry-run` sends no `POST` or `PATCH`.

Before its draft, `release` runs the checks `release_checks` names, `[registry, trust]` when omitted, and stops with nothing published when one fails.  
`trust` runs only with `VERCTL_OWNER_TOKEN`, and is reported as skipped otherwise.  
`release --dry-run` makes every read the release makes and writes nothing, so it needs `GITHUB_TOKEN` and fails where the release would.  
`--crates-io-api` and `--crates-io-index` point a run at another crates.io, such as its staging instance.

## Building blocks and steps

A release is built from blocks (manifest, lockfile, artifact, registry, forge, served files, binary asset, and step).
Any package can replace its lockfile or publish block with a named step, and any stack can declare an ecosystem under `ecosystems` from steps.

Declare each step once under `steps` with either `task` (run as `mise run --raw <task>`) or `run` (an argv), plus optional `writes` and `check`.
Attach steps at `version`, `verify`, or `released` under top-level `at` or per-package `packages[].at`.

Every step receives `VERCTL_PLAN` pointing to a JSON plan file, with GitHub and registry credentials stripped.
Package-scoped steps also receive `VERCTL_PACKAGE`, `VERCTL_VERSION`, `VERCTL_PREVIOUS_VERSION`, `VERCTL_TAG`, and `VERCTL_RELEASE_COMMIT`.

`version` and lockfile steps run before served files render and may modify only tracked or non-ignored untracked files listed in `writes` (gitignored build caches stay out of scope).
After a lockfile step exits zero, verctl parses any declared lockfile it reads (`Cargo.lock`, `bun.lock`, `package-lock.json`, `uv.lock`) to verify the bumped version matches.
`verify` steps run before any draft, publish, or tag and may modify nothing.
`released` steps run after finalization and require `check`; when `check` exits zero, verctl reports `<step>: already` and skips the step.

Packages publish in workspace dependency order based on counting dependencies (Cargo normal, build, target-specific, and versioned dev-dependencies; Bun `dependencies`, `optionalDependencies`, and `peerDependencies`).
A publishing package cannot depend on a non-publishing workspace package, Cargo cycles fail at load, and Bun cycles keep their `.config/ver.toml` order.

## First publish notes

Four details come up often when a repository publishes through verctl for the first time.

### `--access` and restricted registries

The stock `bun` publisher sets `default_argv` to `["--access", "public"]`, which verctl appends only when no non-empty `registry` resolves for the package.
When a package sets `registry: github` (or another non-empty registry URL), verctl passes `--registry` (or `--config` when a `bunfig.toml` exists) and never appends `--access public`, so a restricted package cannot be published as public by accident.
If a restricted package relies on `bunfig.toml` alone without setting `registry` in `.config/ver.toml`, either set `registry` on the package or clear `publishers.bun.default_argv` (`[]`) so `--access public` is not appended.

### `GITHUB_TOKEN` locally

`verctl` reads `GITHUB_TOKEN` (or `GH_TOKEN`) directly from the environment and never calls the `gh` CLI or reads a `gh auth` session.
Signing in with `gh auth login` does not supply a token to `verctl`.
Before running `release`, `release --dry-run`, or `version --pr` locally, export a token explicitly, for example `export GITHUB_TOKEN="$(gh auth token)"`.
`release` requires the token before creating the draft Release and before any registry upload, so a missing token fails upfront instead of after publishing.

### `permission_denied: write_package` on GitHub Packages

On GitHub Packages, `permission_denied: write_package` is a package-settings problem rather than a bad workflow token.
Granting `packages: write` in the workflow is not enough for an existing package.
The package must also be linked to the publishing repository with Write access under its Actions access settings in the GitHub UI, because no public REST API sets that link on an existing package.

### Which `verctl` finalizes a release

In `release.yml`, the `plan` job resolves `verctl` from the mise pin at the checked-out commit and, unless `verctl-artifact` is set, passes that exact version (`packslip:victor-software-house/verctl@<version>`) to every `assets` and `publish` job.
Re-running the same workflow run keeps that run's original commit and pin.
To finalize with a tooling fix, update the pin on the default branch and trigger a new run (`push` or `workflow_dispatch`) from the updated branch.
In a hand-written workflow that checks out an older release commit by SHA, pin the finalizing `verctl` binary from the workflow itself instead of reading the mise pin from the older commit.

## Operator documents

Clap remains the command grammar.  
ctl-core `Surface` renders the shared version, mounted invocation/no-`--`, and visible command-inventory fragments.  
Verctl's Jinja templates retain domain prose, and `operator_docs` byte-compares their renders with `skills/verctl/SKILL.md` and `src/instructions.md`.

## License

MIT.
